use std::io;

use imgproxy_env::Env;
use imgproxy_errorreport_common::testing::{FakeServer, Received, Response};
use imgproxy_errorreport_common::{GOARCH, GOOS, RemoteAddr, hostname};
use serde_json::{Value as Json, json};

use super::*;

const FIXTURE: &str = include_str!("../../errorreport-common/testdata/airbrake.json");

fn config(server: &FakeServer) -> Config {
    Config {
        project_id: 42,
        project_key: "ab-key".to_owned(),
        host: server.url.clone(),
        remote_config_host: server.url.clone(),
        ..Config::default()
    }
}

fn setup() -> (FakeServer, Reporter) {
    let server = FakeServer::start(|_| Response::new(200, "{}"));
    let reporter = Reporter::new(&config(&server)).unwrap().unwrap();
    (server, reporter)
}

/// The next request that is not for the remote configuration.
fn notice(server: &FakeServer) -> Received {
    loop {
        let request = server.next();
        if request.method == "POST" {
            return request;
        }
    }
}

fn meta(pairs: &[(&str, &str)]) -> HashMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Arc::new((*v).to_owned()) as Value))
        .collect()
}

#[test]
fn report() {
    let full = [
        ("Request ID", "abc123"),
        ("Documentation URL", "https://example.com/docs"),
    ];

    for (with_request, pairs) in [
        (true, &full[..]),
        (true, &[]),
        (false, &full[..1]),
        (false, &[]),
    ] {
        let (server, reporter) = setup();
        let req = with_request.then(|| {
            Arc::new(
                Request::get("http://example.com/image.jpg")
                    .body(())
                    .unwrap(),
            )
        });

        reporter.report(&Error::text("boom"), req.as_ref(), &meta(pairs));

        let context = notice(&server).json()["context"].take();
        if with_request {
            assert_eq!(context["url"], "http://example.com/image.jpg");
            assert_eq!(context["httpMethod"], "GET");
        } else {
            assert!(context.get("url").is_none());
            assert!(context.get("httpMethod").is_none());
        }
        for (key, value) in pairs {
            assert_eq!(context[key.to_lowercase().replace(' ', "-")], *value);
        }
    }
}

#[test]
fn report_overrides_wrapped_error_type() {
    let (server, reporter) = setup();
    let wrapped = Error::new(io::Error::other("boom"));

    reporter.report(&wrapped, None, &HashMap::new());

    assert_eq!(
        notice(&server).json()["errors"][0]["type"],
        "std::io::error::Error"
    );
}

/// Compares with a notice of the Go reporter for the same request.
#[test]
fn sends_what_go_sends() {
    let mut go: Json = serde_json::from_str(FIXTURE).unwrap();
    let (server, reporter) = setup();

    let req = Request::get("/unsafe/rs:fit/plain/a%20b.jpg?token=secret&b=2&a=1")
        .header("host", "img.example.com")
        .header("user-agent", "test-agent")
        .header("accept", "image/webp")
        .header("accept", "image/avif")
        .header("authorization", "Bearer abc")
        .header("cookie", "a=b")
        .header("referer", "https://example.com/page")
        .header("x-forwarded-for", "10.0.0.1, 10.0.0.2")
        .header("x-request-id", "req-1")
        .body(())
        .unwrap();
    let mut meta = meta(&[("Request ID", "req-1")]);
    meta.insert(
        "Options".to_owned(),
        Arc::new(json!({"width": 10, "crop": {"gravity": "ce"}, "password": "x"})),
    );

    let err = Error::new(io::Error::other("inner")).with_prefix("prefix");
    reporter.report(&err, Some(&Arc::new(req)), &meta);

    let received = notice(&server);
    assert_eq!(received.uri, "/api/v3/projects/42/notices");
    assert_eq!(received.headers["authorization"], "Bearer ab-key");
    assert_eq!(received.headers["content-type"], "application/json");
    assert_eq!(received.headers["user-agent"], "gobrake/5.6.2");

    let mut notice = received.json();
    let errors = notice["errors"].take();
    go["errors"].take();
    assert_eq!(errors[0]["message"], "prefix: inner");
    assert!(!errors[0]["backtrace"].as_array().unwrap().is_empty());

    let context = notice["context"].as_object_mut().unwrap();
    // The repository depends on where the tests run.
    for key in ["repository", "revision", "lastCheckout"] {
        context.remove(key);
    }
    assert!(context.remove("component").unwrap().is_string());
    assert_eq!(context.remove("language").unwrap(), "rust");
    assert!(context.remove("rootDirectory").unwrap().is_string());
    assert_eq!(context.remove("hostname").unwrap(), hostname());

    let go_context = go["context"].as_object_mut().unwrap();
    for key in [
        "revision",
        "component",
        "language",
        "rootDirectory",
        "hostname",
    ] {
        assert!(go_context.remove(key).is_some(), "{key}");
    }
    // The recording was made on macOS on arm64.
    for (key, value) in [("os", GOOS), ("architecture", GOARCH)] {
        assert!(
            go_context.insert(key.to_owned(), value.into()).is_some(),
            "{key}"
        );
    }
    assert_eq!(notice, go);
}

#[test]
fn the_remote_config_changes_the_host() {
    let errors = FakeServer::start(|_| Response::new(201, "{}"));
    let host = errors.url.clone();
    let configs = FakeServer::start(move |_| {
        Response::new(
            200,
            json!({"settings": [{"name": "errors", "enabled": false, "endpoint": host}]})
                .to_string(),
        )
    });
    let reporter = Reporter::new(&config(&configs)).unwrap().unwrap();

    let request = configs.next();
    assert_eq!(request.method, "GET");
    assert_eq!(
        request.uri,
        format!(
            "/2020-06-18/config/42/config.json?language=rust&notifier_name=gobrake\
             &notifier_version=5.6.2&os={}",
            GOOS
        )
    );

    // The answer is applied soon after it is sent.
    let mut found = None;
    for _ in 0..50 {
        reporter.report(&Error::text("boom"), None, &HashMap::new());
        found = errors.try_next(Duration::from_millis(100));
        if found.is_some() {
            break;
        }
    }
    assert_eq!(found.unwrap().uri, "/api/v3/projects/42/notices");
}

#[test]
fn a_closed_reporter_sends_nothing() {
    let (server, reporter) = setup();
    reporter.close();
    reporter.report(&Error::text("boom"), None, &HashMap::new());

    while let Some(request) = server.try_next(Duration::from_millis(200)) {
        assert_eq!(request.method, "GET");
    }
}

#[test]
fn load_from_env() {
    let config = Config::load_from_env(&Env::default()).unwrap();
    assert_eq!(config.env, "production");
    assert!(Reporter::new(&config).unwrap().is_none());

    let config = Config::load_from_env(&Env::from_pairs([
        ("IMGPROXY_AIRBRAKE_PROJECT_ID", "42"),
        ("IMGPROXY_AIRBRAKE_PROJECT_KEY", "key"),
        ("IMGPROXY_AIRBRAKE_ENVIRONMENT", "staging"),
        ("SOURCE_VERSION", "abc"),
    ]))
    .unwrap();
    assert_eq!(config.project_id, 42);
    assert_eq!(
        (config.project_key.as_str(), config.env.as_str()),
        ("key", "staging")
    );
    assert_eq!(config.revision, "abc");
}

#[test]
fn remote_addr() {
    // gobrake cuts at the first colon, also in an IPv6 address.
    for (addr, expected) in [
        ("@", "@"),
        ("192.0.2.1:80", "192.0.2.1"),
        ("[2001:db8::1]:80", "[2001"),
    ] {
        let (server, reporter) = setup();
        let mut req = Request::get("/a").header("host", "h").body(()).unwrap();
        req.extensions_mut().insert(RemoteAddr(addr.into()));

        reporter.report(&Error::text("boom"), Some(&Arc::new(req)), &HashMap::new());

        assert_eq!(notice(&server).json()["context"]["userAddr"], expected);
    }
}
