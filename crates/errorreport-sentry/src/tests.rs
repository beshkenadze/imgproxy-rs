use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use imgproxy_env::Env;
use imgproxy_errorreport_common::testing::{FakeServer, Received, Response};
use serde_json::{Value as Json, json};

use imgproxy_errorreport_common::{GOARCH, GOOS};

use super::*;

const FIXTURE: &str = include_str!("../../errorreport-common/testdata/sentry.json");

fn setup() -> (FakeServer, Reporter) {
    let server = FakeServer::start(|_| Response::new(200, "{}"));
    let config = Config {
        dsn: format!("{}/7", server.url.replace("http://", "http://public@")),
        ..Config::default()
    };
    let reporter = Reporter::new(&config).unwrap().unwrap();
    (server, reporter)
}

/// The three lines of an envelope with one event.
fn envelope(received: &Received) -> [Json; 3] {
    let lines: Vec<_> = received
        .body
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    lines.try_into().unwrap()
}

fn event(server: &FakeServer) -> Json {
    let [_, _, event] = envelope(&server.next());
    event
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
        reporter.close();

        let event = event(&server);
        if with_request {
            assert_eq!(event["request"]["method"], "GET");
            assert_eq!(event["request"]["url"], "http://example.com/image.jpg");
        } else {
            assert!(event.get("request").is_none());
        }

        let context = event["contexts"].get("Processing context");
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
    reporter.close();

    let event = event(&server);
    let exceptions = event["exception"]["values"].as_array().unwrap();
    assert_eq!(exceptions.last().unwrap()["type"], wrapped.error_type());
    assert_eq!(wrapped.error_type(), "std::io::error::Error");
}

/// Compares with an event of the Go reporter for the same request.
#[test]
fn sends_what_go_sends() {
    let go: Json = serde_json::from_str(FIXTURE).unwrap();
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
    reporter.close();

    let received = server.next();
    assert_eq!(received.method, go["method"]);
    assert_eq!(received.uri, go["uri"]);
    for name in ["User-Agent", "Content-Type"] {
        assert_eq!(
            received.headers[&name.to_lowercase()],
            go["headers"][name],
            "{name}"
        );
    }
    let auth = &received.headers["x-sentry-auth"];
    for part in go["headers"]["X-Sentry-Auth"].as_str().unwrap()["Sentry ".len()..].split(", ") {
        assert!(auth.contains(part), "{auth} has no {part}");
    }

    let [header, item, event] = envelope(&received);
    let go_event = &go["body"][2];
    assert_eq!(item["type"], "event");
    let event_id = header["event_id"].as_str().unwrap().replace('-', "");
    assert_eq!(event["event_id"], event_id);

    // The SDK for Rust leaves out the default level, which is "error".
    assert!(event.get("level").is_none());
    for key in ["release", "environment"] {
        assert_eq!(event[key], go_event[key], "{key}");
    }
    assert_eq!(event["sdk"]["name"], go_event["sdk"]["name"]);
    assert_eq!(event["sdk"]["version"], go_event["sdk"]["version"]);
    assert_eq!(event["platform"], "native");
    assert_eq!(
        event["server_name"],
        imgproxy_errorreport_common::hostname()
    );

    let mut request = event["request"].clone();
    // The SDK for Rust keeps the URL parsed, so the space is escaped.
    assert_eq!(
        request["url"],
        "http://img.example.com/unsafe/rs:fit/plain/a%20b.jpg"
    );
    request["url"] = go_event["request"]["url"].clone();
    assert_eq!(request, go_event["request"]);

    let contexts = &event["contexts"];
    let mut processing = contexts["Processing context"].clone();
    assert_eq!(processing["type"], "unknown");
    processing.as_object_mut().unwrap().remove("type");
    assert_eq!(processing, go_event["contexts"]["Processing context"]);
    assert_eq!(contexts["device"]["arch"], GOARCH);
    assert_eq!(contexts["os"]["name"], GOOS);
    assert_eq!(contexts["trace"]["trace_id"].as_str().unwrap().len(), 32);

    let exceptions = event["exception"]["values"].as_array().unwrap();
    let outer = exceptions.last().unwrap();
    assert_eq!(outer["value"], "prefix: inner");
    assert_eq!(outer["mechanism"]["type"], "generic");
    assert_eq!(exceptions[0]["mechanism"]["type"], "chained");
    assert!(exceptions[0].get("stacktrace").is_none());

    // The outermost call comes first.
    let frames = outer["stacktrace"]["frames"].as_array().unwrap();
    let last = frames.last().unwrap();
    assert!(
        last["module"]
            .as_str()
            .unwrap()
            .starts_with("imgproxy_errorreport_sentry"),
        "{last}"
    );
    assert_eq!(last["in_app"], true);
}

#[test]
fn config() {
    let config = Config::load_from_env(&Env::default()).unwrap();
    assert_eq!(config.release, "imgproxy@4.0.28");
    assert_eq!(config.environment, "production");
    assert!(Reporter::new(&config).unwrap().is_none());

    let config = Config::load_from_env(&Env::from_pairs([
        ("IMGPROXY_SENTRY_DSN", "https://key@example.com/1"),
        ("IMGPROXY_SENTRY_RELEASE", "r"),
        ("IMGPROXY_SENTRY_ENVIRONMENT", "e"),
    ]))
    .unwrap();
    assert_eq!(config.dsn, "https://key@example.com/1");
    assert_eq!(
        (config.release.as_str(), config.environment.as_str()),
        ("r", "e")
    );

    let invalid = Config {
        dsn: "nonsense".to_owned(),
        ..config
    };
    let err = Reporter::new(&invalid).err().unwrap();
    assert_eq!(err.to_string(), "[Sentry] DsnParseError: invalid scheme");
}

/// A server that holds every answer until the sender is dropped, and tells when
/// a request arrives.
fn blocked_server() -> (FakeServer, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (arrived, arrivals) = mpsc::channel();
    let (gate, wait) = mpsc::channel::<()>();
    let server = FakeServer::start(move |_| {
        let _ = arrived.send(());
        let _ = wait.recv();
        Response::new(200, "{}")
    });
    (server, arrivals, gate)
}

fn reporter_for(server: &FakeServer) -> Reporter {
    Reporter::new(&Config {
        dsn: format!("{}/7", server.url.replace("http://", "http://public@")),
        ..Config::default()
    })
    .unwrap()
    .unwrap()
}

#[test]
fn a_thousand_events_wait_besides_the_active_one() {
    let (server, arrivals, gate) = blocked_server();
    let reporter = reporter_for(&server);

    reporter.report(&Error::text("boom"), None, &HashMap::new());
    arrivals.recv_timeout(Duration::from_secs(20)).unwrap();
    for _ in 0..1000 {
        reporter.report(&Error::text("boom"), None, &HashMap::new());
    }
    // As in Go, the newest event is lost.
    reporter.report(&Error::text("dropped"), None, &HashMap::new());
    drop(gate);

    for _ in 0..1001 {
        assert_eq!(event(&server)["exception"]["values"][0]["value"], "boom");
    }
    assert!(server.try_next(Duration::from_millis(200)).is_none());
}

#[test]
fn close_has_a_limit() {
    let (server, arrivals, _gate) = blocked_server();
    let reporter = reporter_for(&server);

    for _ in 0..100 {
        reporter.report(&Error::text("boom"), None, &HashMap::new());
    }
    arrivals.recv_timeout(Duration::from_secs(20)).unwrap();

    let (done, closed) = mpsc::channel();
    std::thread::spawn(move || {
        reporter.close();
        let _ = done.send(());
    });
    closed
        .recv_timeout(FLUSH_TIMEOUT + Duration::from_secs(5))
        .expect("close did not return in time");
}

#[test]
fn stops_while_rate_limited() {
    let server = FakeServer::start(|_| Response::new(429, "").header("Retry-After", "100"));
    let reporter = reporter_for(&server);

    for _ in 0..3 {
        reporter.report(&Error::text("boom"), None, &HashMap::new());
    }
    reporter.close();

    server.next();
    assert!(server.try_next(Duration::ZERO).is_none());
}

/// The head of the answer is there at once, its body only later.
#[test]
fn the_answer_is_read_before_the_delivery_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (gate, wait) = mpsc::channel::<()>();
    let url = format!("http://key@{}/7", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 1024]).unwrap();
        stream
            .write_all(b"HTTP/1.1 429 Limited\r\nRetry-After: 100\r\nContent-Length: 2\r\n\r\na")
            .unwrap();
        let _ = wait.recv();
        stream.write_all(b"b").unwrap();
        // The request has to be read before the connection ends.
        let _ = stream.read_to_end(&mut Vec::new());
    });

    let config = Config {
        dsn: url,
        ..Config::default()
    };
    let reporter = Reporter::new(&config).unwrap().unwrap();
    reporter.report(&Error::text("boom"), None, &HashMap::new());

    assert!(!reporter.delivery.flush(Some(Duration::from_millis(500))));
    gate.send(()).unwrap();
    assert!(reporter.delivery.flush(Some(FLUSH_TIMEOUT)));
}
