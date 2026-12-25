//! The exporters reach a collector over both protocols with the settings from
//! the environment.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use common::{Collector, LIMIT, tls_file};
use http::{Request, Response};
use http_body_util::{BodyExt, Empty};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use imgproxy_env::Env;
use imgproxy_monitoring_otel::{Config, Otel};
use imgproxy_monitoring_stats::Stats;
use tokio::net::{TcpListener, TcpStream, UnixListener};
use tokio::sync::mpsc;
use tokio::time::timeout;

async fn start(env: &Env) -> Otel {
    let config = Config::load_from_env(env).unwrap();
    timeout(LIMIT, Otel::new(&config, Arc::new(Stats::new(4)), 0, env))
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

async fn exports(protocol: &str, paths: [&str; 3]) {
    let collector = Collector::start().await;
    let endpoint = format!("http://{}", collector.addr);
    let env = Env::from_pairs([
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "1"),
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE_METRICS", "1"),
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE_LOGS", "1"),
        ("AWS_EC2_METADATA_DISABLED", "true"),
        ("OTEL_EXPORTER_OTLP_PROTOCOL", protocol),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", &endpoint),
        ("OTEL_EXPORTER_OTLP_HEADERS", "X-Key=a%20b"),
        ("OTEL_EXPORTER_OTLP_TRACES_COMPRESSION", "gzip"),
    ]);
    let otel = start(&env).await;

    // A critical log does not wait for the batch.
    let sink = otel.log_sink().unwrap();
    let before = Instant::now();
    sink.emit(SystemTime::now(), 16, "critical", Vec::new());
    assert!(before.elapsed() < LIMIT / 10);
    assert_eq!(collector.requests(paths[2]).len(), 1);

    let span = otel.start_request(&Request::new(()), "/", "");
    otel.finish(&span);
    timeout(LIMIT, otel.stop()).await.unwrap();

    for path in paths {
        let requests = collector.requests(path);
        assert_eq!(requests.len(), 1, "{path}");
        assert!(!requests[0].body.is_empty());
        assert_eq!(requests[0].headers["x-key"], "a b");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_over_http() {
    exports("http/protobuf", ["/v1/traces", "/v1/metrics", "/v1/logs"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_over_grpc() {
    let path =
        |signal, name| format!("/opentelemetry.proto.collector.{signal}.v1.{name}Service/Export");
    exports(
        "grpc",
        [
            &path("trace", "Trace"),
            &path("metrics", "Metrics"),
            &path("logs", "Logs"),
        ],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_over_tls() {
    let pem = |name: &str| {
        let pem = std::fs::read_to_string(tls_file(name)).unwrap();
        pem.replace('\n', "\\n")
    };
    let imgproxy_vars = [
        ("IMGPROXY_OPEN_TELEMETRY_SERVER_CERT", pem("ca.pem")),
        ("IMGPROXY_OPEN_TELEMETRY_CLIENT_CERT", pem("client.pem")),
        ("IMGPROXY_OPEN_TELEMETRY_CLIENT_KEY", pem("client.key")),
    ];
    let otel_vars = [
        ("OTEL_EXPORTER_OTLP_CERTIFICATE", tls_file("ca.pem")),
        (
            "OTEL_EXPORTER_OTLP_CLIENT_CERTIFICATE",
            tls_file("client.pem"),
        ),
        ("OTEL_EXPORTER_OTLP_CLIENT_KEY", tls_file("client.key")),
    ];

    for (protocol, path) in [
        ("http", "/v1/traces"),
        (
            "grpc",
            "/opentelemetry.proto.collector.trace.v1.TraceService/Export",
        ),
    ] {
        for (vars, len, want) in [
            (&imgproxy_vars, 3, 1),
            (&otel_vars, 3, 1),
            // Without the certificate of the client.
            (&otel_vars, 1, 0),
        ] {
            let collector = Collector::start_tls().await;
            let mut env = Env::from_pairs([
                ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "1"),
                ("AWS_EC2_METADATA_DISABLED", "true"),
                ("OTEL_EXPORTER_OTLP_PROTOCOL", protocol),
                ("OTEL_EXPORTER_OTLP_TIMEOUT", "2000"),
            ]);
            env.insert(
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                format!("https://{}", collector.addr),
            );
            for (name, value) in &vars[..len] {
                env.insert(*name, value.clone());
            }

            let otel = start(&env).await;
            otel.finish(&otel.start_request(&Request::new(()), "/", ""));
            timeout(LIMIT, otel.stop()).await.unwrap();
            assert_eq!(collector.requests(path).len(), want, "{protocol} {vars:?}");
        }
    }
}

#[tokio::test]
async fn rejects_bad_certificates() {
    let read = |name: &str| std::fs::read_to_string(tls_file(name)).unwrap();
    for (server_cert, client_key, want) in [
        ("bad".to_owned(), "", "can't load OpenTelemetry server cert"),
        (
            read("ca.pem"),
            "server.key",
            "can't load OpenTelemetry client cert/key pair: ",
        ),
    ] {
        let config = Config {
            enable: true,
            server_cert,
            client_cert: read("client.pem"),
            client_key: read(if client_key.is_empty() {
                "client.key"
            } else {
                client_key
            }),
            ..Config::default()
        };
        let res = Otel::new(&config, Arc::default(), 0, &Env::default()).await;
        let err = res.err().unwrap().to_string();
        assert!(err.starts_with(want), "{err}");
    }
}

const GRPC_TRACES: &str = "/opentelemetry.proto.collector.trace.v1.TraceService/Export";

/// Sends one span and stops.
async fn send_trace(env: &Env) {
    let otel = start(env).await;
    otel.finish(&otel.start_request(&Request::new(()), "/", ""));
    timeout(LIMIT, otel.stop()).await.unwrap();
}

fn env(endpoint: &str, pairs: &[(&str, &str)]) -> Env {
    let mut env = Env::from_pairs([
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "1"),
        ("AWS_EC2_METADATA_DISABLED", "true"),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint),
    ]);
    for (name, value) in pairs {
        env.insert(*name, *value);
    }
    env
}

/// The line blocks the only thread of the runtime until it is exported.
#[tokio::test]
async fn critical_log_on_a_current_thread_runtime() {
    for (protocol, path) in [
        ("http", "/v1/logs"),
        (
            "grpc",
            "/opentelemetry.proto.collector.logs.v1.LogsService/Export",
        ),
    ] {
        let collector = Collector::start_on_thread();
        let endpoint = format!("http://{}", collector.addr);
        let vars = [
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE_LOGS", "1"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", protocol),
        ];
        let otel = start(&env(&endpoint, &vars)).await;

        let before = Instant::now();
        let sink = otel.log_sink().unwrap();
        sink.emit(SystemTime::now(), 16, "critical", Vec::new());
        assert!(before.elapsed() < Duration::from_secs(3), "{protocol}");
        assert_eq!(collector.requests(path).len(), 1, "{protocol}");
        timeout(LIMIT, otel.stop()).await.unwrap();
    }
}

/// Answers a gRPC call with the head of a response and nothing else. The channel
/// tells about the start and the end of each connection.
async fn start_stuck_collector() -> (String, mpsc::UnboundedReceiver<&'static str>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let sender = sender.clone();
            tokio::spawn(async move {
                sender.send("start").unwrap();
                let service = service_fn(|_| async {
                    let never = std::future::pending::<Option<Result<_, std::io::Error>>>();
                    Response::builder()
                        .header("content-type", "application/grpc")
                        .body(
                            Empty::<Bytes>::new()
                                .map_err(|e| match e {})
                                .with_trailers(never),
                        )
                });
                let http = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
                let _ = http.serve_connection(TokioIo::new(stream), service).await;
                let _ = sender.send("end");
            });
        }
    });
    (endpoint, receiver)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_covers_the_whole_grpc_call() {
    let (endpoint, _connections) = start_stuck_collector().await;
    let env = env(&endpoint, &[("OTEL_EXPORTER_OTLP_TIMEOUT", "300")]);

    let before = Instant::now();
    send_trace(&env).await;
    let elapsed = before.elapsed();
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_a_stuck_export() {
    let (endpoint, mut connections) = start_stuck_collector().await;
    let env = env(&endpoint, &[("OTEL_EXPORTER_OTLP_TIMEOUT", "600000")]);
    let otel = start(&env).await;
    otel.finish(&otel.start_request(&Request::new(()), "/", ""));
    timeout(LIMIT, otel.stop()).await.unwrap();

    // `otel` is still alive.
    for want in ["start", "end"] {
        let event = timeout(LIMIT / 4, connections.recv()).await;
        assert_eq!(event.expect(want), Some(want));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unix_socket_with_certificates_uses_tls() {
    let collector = Collector::start_tls().await;
    let dir = std::env::temp_dir().join(format!("otel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("a b");
    let listener = UnixListener::bind(&socket).unwrap();
    let addr = collector.addr.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut server = TcpStream::connect(&addr).await.unwrap();
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });

    let files = ["ca.pem", "client.pem", "client.key"].map(tls_file);
    let vars = [
        ("OTEL_EXPORTER_OTLP_CERTIFICATE", files[0].as_str()),
        ("OTEL_EXPORTER_OTLP_CLIENT_CERTIFICATE", &files[1]),
        ("OTEL_EXPORTER_OTLP_CLIENT_KEY", &files[2]),
        ("OTEL_EXPORTER_OTLP_TIMEOUT", "2000"),
    ];
    let endpoint = format!("unix://{}/a%20b?query#fragment", dir.display());
    send_trace(&env(&endpoint, &vars)).await;
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(collector.requests(GRPC_TRACES).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn headers_do_not_contradict_the_body() {
    let collector = Collector::start().await;
    let vars = [
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http"),
        ("OTEL_EXPORTER_OTLP_COMPRESSION", "gzip"),
        (
            "OTEL_EXPORTER_OTLP_HEADERS",
            "Content-Type=text/plain,Content-Encoding=identity,X+Token=secret",
        ),
    ];
    send_trace(&env(&format!("http://{}", collector.addr), &vars)).await;

    let headers = &collector.requests("/v1/traces")[0].headers;
    assert_eq!(headers["content-type"], "application/x-protobuf");
    assert_eq!(headers["content-encoding"], "gzip");
    assert_eq!(headers["x+token"], "secret");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_binary_metadata() {
    let collector = Collector::start().await;
    let vars = [(
        "OTEL_EXPORTER_OTLP_HEADERS",
        "token-bin=abc,Raw-bin=%FF%00,Key=v",
    )];
    send_trace(&env(&format!("http://{}", collector.addr), &vars)).await;

    let headers = &collector.requests(GRPC_TRACES)[0].headers;
    assert_eq!(headers["token-bin"], "YWJj");
    assert_eq!(headers["raw-bin"], "/wA");
    assert_eq!(headers["key"], "v");
}

/// The host is valid for Go, but not for the HTTP client.
#[tokio::test]
async fn error_does_not_show_the_endpoint() {
    let vars = [("OTEL_EXPORTER_OTLP_PROTOCOL", "http")];
    let env = env("http://a<b/private-token", &vars);
    let config = Config::load_from_env(&env).unwrap();
    let res = Otel::new(&config, Arc::default(), 0, &env).await;
    assert_eq!(
        res.err().unwrap().to_string(),
        "can't connect to OpenTelemetry collector for traces: invalid URL"
    );
}
