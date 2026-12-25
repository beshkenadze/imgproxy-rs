use std::io;

use imgproxy_env::Env;
use imgproxy_errorreport_common::testing::{FakeServer, Response};
use imgproxy_errorreport_common::{GOOS, RemoteAddr, hostname};
use serde_json::{Value as Json, json};

use super::*;

const TEST_KEY: &str = "166f5ad3590596f9aa8d601ea89af845";
const FIXTURE: &str = include_str!("../../errorreport-common/testdata/bugsnag.json");

fn setup() -> (FakeServer, Reporter) {
    let server = FakeServer::start(|_| Response::new(200, ""));
    let reporter = Reporter::new(&Config {
        key: TEST_KEY.to_owned(),
        endpoint: Some(format!("{}/notify", server.url)),
        ..Config::default()
    })
    .unwrap()
    .unwrap();
    (server, reporter)
}

fn event(server: &FakeServer) -> Json {
    let report = server.next().json();
    assert_eq!(report["events"].as_array().unwrap().len(), 1);
    report["events"][0].clone()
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

        let event = event(&server);
        if with_request {
            assert_eq!(event["request"]["httpMethod"], "GET");
            assert_eq!(event["request"]["url"], "http://example.com/image.jpg");
        } else {
            assert!(event.get("request").is_none());
        }

        let context = event["metaData"].get("Processing Context");
        assert_eq!(context.is_some(), !pairs.is_empty());
        for (key, value) in pairs {
            assert_eq!(context.unwrap()[key], *value);
        }
    }
}

#[test]
fn report_overrides_wrapped_error_type() {
    let (server, reporter) = setup();
    let wrapped = Error::new(io::Error::other("boom"));

    reporter.report(&wrapped, None, &HashMap::new());

    assert_eq!(
        event(&server)["exceptions"][0]["errorClass"],
        "std::io::error::Error"
    );
    assert_eq!(wrapped.error_type(), "std::io::error::Error");
}

/// Compares with a report of the Go reporter for the same request.
#[test]
fn sends_what_go_sends() {
    let mut go: Json = serde_json::from_str(FIXTURE).unwrap();
    let (server, reporter) = setup();

    let mut req = Request::get("/unsafe/rs:fit/plain/a%20b.jpg?token=secret&b=2&a=1")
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
    req.extensions_mut()
        .insert(RemoteAddr("192.0.2.1:1234".into()));
    let mut meta = meta(&[("Request ID", "req-1")]);
    meta.insert(
        "Options".to_owned(),
        Arc::new(json!({"width": 10, "crop": {"gravity": "ce"}, "password": "x"})),
    );

    let err = Error::new(io::Error::other("inner")).with_prefix("prefix");
    reporter.report(&err, Some(&Arc::new(req)), &meta);

    let received = server.next();
    assert_eq!(received.method, go["method"]);
    assert_eq!(received.uri, go["uri"]);
    for name in ["Bugsnag-Api-Key", "Bugsnag-Payload-Version", "Content-Type"] {
        assert_eq!(
            received.headers[&name.to_lowercase()],
            go["headers"][name],
            "{name}"
        );
    }
    assert_eq!(
        received.headers["bugsnag-sent-at"].len(),
        "2026-12-25T06:47:28Z".len()
    );

    let mut report = received.json();
    let go = &mut go["body"][0];

    let exceptions = report["events"][0]["exceptions"].take();
    go["events"][0]["exceptions"].take();
    go["events"][0]["device"]
        .as_object_mut()
        .unwrap()
        .remove("runtimeVersions");
    go["events"][0]["device"]["hostname"] = hostname().into();
    // The recording was made on macOS.
    go["events"][0]["device"]["osName"] = GOOS.into();
    assert_eq!(report, *go);

    assert_eq!(exceptions[0]["message"], "prefix: inner");
    assert_eq!(exceptions[1]["message"], "inner");
    assert_eq!(exceptions[1]["stacktrace"], json!([]));
    let frame = &exceptions[0]["stacktrace"][0];
    assert_eq!(frame["method"], "sends_what_go_sends");
    assert!(frame["file"].as_str().unwrap().ends_with("tests.rs"));
}

#[test]
fn filters_the_query() {
    let url = |uri: &str| payload::url(&Request::get(uri).header("host", "h").body(()).unwrap());

    assert_eq!(url("/a?b=1&a=2"), "http://h/a?b=1&a=2");
    assert_eq!(
        url("/a?b=1&my_password=x&a=2"),
        "http://h/a?a=2&b=1&my_password=[FILTERED]"
    );
    assert_eq!(
        url("/a%20b?p=%zz&password=x"),
        "http://h/a%20b?p=%zz&password=x"
    );
}

#[test]
fn does_not_send_with_an_invalid_key() {
    let server = FakeServer::start(|_| Response::new(200, ""));
    let reporter = Reporter::new(&Config {
        key: "short".to_owned(),
        endpoint: Some(server.url.clone()),
        ..Config::default()
    })
    .unwrap()
    .unwrap();

    reporter.report(&Error::text("boom"), None, &HashMap::new());
    reporter.close();
    assert!(server.try_next(Duration::ZERO).is_none());
}

#[test]
fn config() {
    let config = Config::load_from_env(&Env::default()).unwrap();
    assert_eq!(config.stage, "production");
    assert!(Reporter::new(&config).unwrap().is_none());

    let config = Config::load_from_env(&Env::from_pairs([
        ("IMGPROXY_BUGSNAG_KEY", "00000abc"),
        ("IMGPROXY_BUGSNAG_STAGE", "staging"),
        // imgproxy never makes the Go SDK read its own variables.
        ("BUGSNAG_NOTIFY_ENDPOINT", "http://example.com"),
    ]))
    .unwrap();
    assert_eq!(config.stage, "staging");
    assert_eq!(
        config.notify_endpoint(),
        "https://notify.bugsnag.smartbear.com"
    );

    let config = Config {
        key: TEST_KEY.to_owned(),
        ..config
    };
    assert_eq!(config.notify_endpoint(), "https://notify.bugsnag.com");
}

#[test]
fn remote_addr() {
    for (addr, user) in [("@", "@"), ("[2001:db8::1]:80", "[2001:db8::1]")] {
        let (server, reporter) = setup();
        let mut req = Request::get("/a").header("host", "h").body(()).unwrap();
        req.extensions_mut().insert(RemoteAddr(addr.into()));

        reporter.report(&Error::text("boom"), Some(&Arc::new(req)), &HashMap::new());

        let event = event(&server);
        assert_eq!(event["request"]["clientIp"], addr);
        assert_eq!(event["user"]["id"], user);
    }
}

#[test]
fn leaves_out_an_empty_address() {
    for (addr, client_ip) in [("", None), (":80", Some(":80"))] {
        let (server, reporter) = setup();
        let mut req = Request::get("/a").header("host", "h").body(()).unwrap();
        req.extensions_mut().insert(RemoteAddr(addr.into()));

        reporter.report(&Error::text("boom"), Some(&Arc::new(req)), &HashMap::new());

        let event = event(&server);
        assert_eq!(
            event["request"].get("clientIp"),
            client_ip.map(Json::from).as_ref()
        );
        assert_eq!(event["user"], json!({}));
    }
}

#[test]
fn leaves_out_an_empty_referer() {
    let (server, reporter) = setup();
    let req = Request::get("/a")
        .header("host", "h")
        .header("referer", "")
        .body(())
        .unwrap();

    reporter.report(&Error::text("boom"), Some(&Arc::new(req)), &HashMap::new());

    let request = event(&server)["request"].take();
    assert!(request.get("referer").is_none());
    assert_eq!(request["headers"]["Referer"], "");
}
