use std::io;
use std::sync::mpsc;

use imgproxy_errorreport_common::testing::{FakeServer, Response};
use serde_json::{Value as Json, json};

use super::*;

const FIXTURE: &str = include_str!("../../errorreport-common/testdata/honeybadger.json");

fn setup(respond: impl Fn() -> Response + Send + 'static) -> (FakeServer, Reporter) {
    let server = FakeServer::start(move |_| respond());
    let reporter = Reporter::new(&Config {
        key: "hb-key".to_owned(),
        endpoint: format!("{}/replaced", server.url),
        ..Config::default()
    })
    .unwrap()
    .unwrap();
    (server, reporter)
}

fn created() -> Response {
    Response::new(201, "{}")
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

    for (with_request, pairs, expected) in [
        (
            true,
            &full[..],
            json!({
                "HTTP_X_REQUEST_ID": "req-1",
                "REQUEST_ID": "abc123",
                "DOCUMENTATION_URL": "https://example.com/docs",
            }),
        ),
        (true, &[], json!({"HTTP_X_REQUEST_ID": "req-1"})),
        (false, &full[..1], json!({"REQUEST_ID": "abc123"})),
        (false, &[], json!({})),
    ] {
        let (server, reporter) = setup(created);
        let req = with_request.then(|| {
            Arc::new(
                Request::get("http://example.com/image.jpg")
                    .header("X-Request-ID", "req-1")
                    .body(())
                    .unwrap(),
            )
        });

        reporter.report(&Error::text("boom"), req.as_ref(), &meta(pairs));
        reporter.close();

        assert_eq!(server.next().json()["request"]["cgi_data"], expected);
    }
}

#[test]
fn report_overrides_wrapped_error_type() {
    let (server, reporter) = setup(created);
    let wrapped = Error::new(io::Error::other("boom"));

    reporter.report(&wrapped, None, &HashMap::new());
    reporter.close();

    assert_eq!(
        server.next().json()["error"]["class"],
        "std::io::error::Error"
    );
}

/// Compares with a notice of the Go reporter for the same request.
#[test]
fn sends_what_go_sends() {
    let mut go: Json = serde_json::from_str(FIXTURE).unwrap();
    let (server, reporter) = setup(created);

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

    let received = server.next();
    assert_eq!(received.method, go["method"]);
    assert_eq!(received.uri, go["uri"]);
    for name in ["X-Api-Key", "Accept", "Content-Type"] {
        assert_eq!(
            received.headers[&name.to_lowercase()],
            go["headers"][name],
            "{name}"
        );
    }

    let mut notice = received.json();
    let go = &mut go["body"][0];

    let error = notice["error"].take();
    let go_error = go["error"].take();
    for key in ["fingerprint", "tags"] {
        assert_eq!(error[key], go_error[key], "{key}");
    }
    assert_eq!(error["message"], "prefix: inner");
    assert_eq!(
        error["token"].as_str().unwrap().len(),
        go_error["token"].as_str().unwrap().len()
    );
    let frame = &error["backtrace"][0];
    assert!(
        frame["method"]
            .as_str()
            .unwrap()
            .contains("sends_what_go_sends")
    );
    assert!(frame["number"].as_str().unwrap().parse::<u32>().unwrap() > 0);

    // These differ for every process.
    for key in ["time", "pid", "stats", "hostname", "project_root"] {
        let value = notice["server"]
            .as_object_mut()
            .unwrap()
            .remove(key)
            .unwrap();
        let go_value = go["server"].as_object_mut().unwrap().remove(key).unwrap();
        assert_eq!(value.is_string(), go_value.is_string(), "{key}");
        assert_eq!(value.is_number(), go_value.is_number(), "{key}");
        assert_eq!(value.is_object(), go_value.is_object(), "{key}");
    }
    assert_eq!(notice, *go);
}

#[test]
fn a_failed_delivery_does_not_stop_the_next_one() {
    let (server, reporter) = setup(|| Response::new(500, "no"));

    for _ in 0..2 {
        reporter.report(&Error::text("boom"), None, &HashMap::new());
    }
    reporter.close();

    assert_eq!(server.next().uri, "/v1/notices");
    assert_eq!(server.next().uri, "/v1/notices");
}

#[test]
fn is_disabled_without_a_key() {
    assert!(Reporter::new(&Config::default()).unwrap().is_none());
}

#[test]
fn a_hundred_notices_wait_besides_the_active_one() {
    let (arrived, arrivals) = mpsc::channel();
    let (gate, wait) = mpsc::channel::<()>();
    let (server, reporter) = setup(move || {
        let _ = arrived.send(());
        let _ = wait.recv();
        created()
    });
    let report = |message: &str| reporter.report(&Error::text(message), None, &HashMap::new());

    report("active");
    arrivals.recv_timeout(Duration::from_secs(20)).unwrap();
    for _ in 0..100 {
        report("waiting");
    }
    report("dropped");
    drop(gate);
    reporter.close();

    for _ in 0..101 {
        assert_ne!(server.next().json()["error"]["message"], "dropped");
    }
    assert!(server.try_next(Duration::ZERO).is_none());
}
