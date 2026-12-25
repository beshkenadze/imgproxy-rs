//! What the backends send without a request. A test here adds a hook to the
//! global logger, so it has a binary of its own.

use std::collections::BTreeMap;
use std::time::Duration;

use aws_smithy_cbor::Decoder;
use aws_smithy_cbor::data::Type;
use imgproxy_env::Env;
use imgproxy_errorreport_common::testing::{FakeServer, Response};
use imgproxy_logger::{Attr, Level};
use imgproxy_monitoring::{Config, Monitoring};
use tokio::sync::Mutex;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

/// Every hook gets the records of all tests, so only one of them logs at a time.
static LOGGER: Mutex<()> = Mutex::const_new(());

fn contains(body: &[u8], text: &str) -> bool {
    body.windows(text.len()).any(|part| part == text.as_bytes())
}

fn env(pairs: &[(&str, &str)]) -> Env {
    let mut env = Env::from_pairs([
        ("AWS_EC2_METADATA_DISABLED", "true"),
        ("AWS_ACCESS_KEY_ID", "key"),
        ("AWS_SECRET_ACCESS_KEY", "fake"),
        ("AWS_CONFIG_FILE", "/nonexistent"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent"),
    ]);
    for (name, value) in pairs {
        env.insert(*name, *value);
    }
    env
}

fn log_env(collector: &FakeServer, pairs: &[(&str, &str)]) -> Env {
    let mut env = env(pairs);
    for (name, value) in [
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "true"),
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE_LOGS", "true"),
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", &collector.url),
    ] {
        env.insert(name, value);
    }
    env
}

#[tokio::test(flavor = "multi_thread")]
async fn logs_reach_opentelemetry() {
    let _logger = LOGGER.lock().await;
    let collector = FakeServer::start(|_| Response::new(200, ""));
    let env = log_env(&collector, &[]);
    let config = Config::load_from_env(&env).unwrap();
    let ctx = CancellationToken::new();
    let m = Monitoring::new(&ctx, &config, 1, &env).await.unwrap();

    let attrs = vec![Attr::new("request_id", "id-1".to_owned())];
    imgproxy_logger::log(Level::Warn, "a log line", attrs);
    m.stop().await;

    let request = collector.next();
    assert_eq!(request.uri, "/v1/logs");
    for text in ["a log line", "request_id", "id-1"] {
        assert!(contains(&request.body, text), "{text}");
    }
}

/// CloudWatch comes after OpenTelemetry.
#[tokio::test(flavor = "multi_thread")]
async fn error_of_a_later_backend_reaches_opentelemetry() {
    let _logger = LOGGER.lock().await;
    let collector = FakeServer::start(|_| Response::new(200, ""));
    let vars = [
        ("IMGPROXY_CLOUD_WATCH_SERVICE_NAME", "service"),
        ("AWS_PROFILE", "missing"),
    ];
    let env = log_env(&collector, &vars);
    let config = Config::load_from_env(&env).unwrap();
    let ctx = CancellationToken::new();
    let m = Monitoring::new(&ctx, &config, 1, &env).await;
    let err = m.err().unwrap().to_string();
    assert!(err.starts_with("can't load CloudWatch config"), "{err}");

    imgproxy_logger::log(Level::Critical, err.clone(), Vec::new());
    let request = collector.try_next(Duration::ZERO);
    assert!(contains(&request.expect("no record").body, &err));
}

fn cloudwatch_env(service: &FakeServer) -> Env {
    env(&[
        ("IMGPROXY_CLOUD_WATCH_SERVICE_NAME", "my-service"),
        ("AWS_ENDPOINT_URL_CLOUDWATCH", &service.url),
    ])
}

/// The value of each metric of a CloudWatch request.
fn gauges(body: &[u8]) -> BTreeMap<String, f64> {
    let at_end = |d: &Decoder| d.datatype().unwrap() == Type::Break;
    let mut gauges = BTreeMap::new();
    let mut d = Decoder::new(body);

    d.map().unwrap();
    while !at_end(&d) {
        if d.str().unwrap() != "MetricData" {
            d.skip().unwrap();
            continue;
        }
        for _ in 0..d.list().unwrap().unwrap() {
            let (mut name, mut value) = (None, None);
            d.map().unwrap();
            while !at_end(&d) {
                match &*d.str().unwrap() {
                    "MetricName" => name = Some(d.string().unwrap()),
                    "Value" => value = Some(d.double().unwrap()),
                    _ => d.skip().unwrap(),
                }
            }
            d.skip().unwrap();
            gauges.insert(name.unwrap(), value.unwrap());
        }
    }
    gauges
}

#[tokio::test(flavor = "multi_thread")]
async fn metrics_reach_cloudwatch() {
    let service = FakeServer::start(|_| Response::new(200, ""));
    let env = cloudwatch_env(&service);
    let mut config = Config::load_from_env(&env).unwrap();
    config.cloudwatch.metrics_interval = Duration::from_millis(50);
    let ctx = CancellationToken::new();
    let m = Monitoring::new(&ctx, &config, 8, &env).await.unwrap();
    for _ in 0..2 {
        m.stats().inc_requests_in_progress();
    }
    m.stats().inc_images_in_progress();

    let requests = tokio::task::spawn_blocking(move || {
        // The first one can be older than the values, the third one cannot.
        (service.next(), service.next(), service.next())
    });
    let body = requests.await.unwrap().2.body;
    m.stop().await;

    assert!(contains(&body, "my-service"));
    let want = [
        ("Workers", 8.0),
        ("RequestsInProgress", 2.0),
        ("ImagesInProgress", 1.0),
        ("ConcurrencyUtilization", 25.0),
        ("WorkersUtilization", 25.0),
        // libvips does not run here.
        ("VipsMemory", 0.0),
        ("VipsMaxMemory", 0.0),
        ("VipsAllocs", 0.0),
    ];
    assert_eq!(gauges(&body), want.map(|(k, v)| (k.to_owned(), v)).into());
}

/// Go derives the context of the collector from the one of the application.
#[tokio::test(flavor = "multi_thread")]
async fn cancellation_stops_cloudwatch() {
    let service = FakeServer::start(|_| Response::new(200, ""));
    let env = cloudwatch_env(&service);
    let mut config = Config::load_from_env(&env).unwrap();
    config.cloudwatch.metrics_interval = Duration::from_millis(50);
    let ctx = CancellationToken::new();
    let _m = Monitoring::new(&ctx, &config, 1, &env).await.unwrap();

    let service = tokio::task::spawn_blocking(move || {
        service.next();
        service
    });
    let service = service.await.unwrap();
    ctx.cancel();

    // What was on its way.
    sleep(Duration::from_millis(500)).await;
    while service.try_next(Duration::ZERO).is_some() {}
    sleep(Duration::from_millis(500)).await;
    assert!(service.try_next(Duration::ZERO).is_none());
}

/// Go never calls the validator of the Datadog config.
#[tokio::test(flavor = "multi_thread")]
async fn datadog_starts_with_any_port() {
    for (metrics, name, port) in [
        ("false", "DD_DOGSTATSD_PORT", "0"),
        ("true", "DD_DOGSTATSD_PORT", "0"),
        ("true", "DD_DOGSTATSD_PORT", "65536"),
        ("false", "DD_TRACE_AGENT_PORT", "0"),
        ("false", "DD_TRACE_AGENT_PORT", "65536"),
    ] {
        let env = env(&[
            ("IMGPROXY_DATADOG_ENABLE", "true"),
            ("IMGPROXY_DATADOG_ENABLE_ADDITIONAL_METRICS", metrics),
            ("DD_AGENT_HOST", "127.0.0.1"),
            (name, port),
        ]);
        let config = Config::load_from_env(&env).unwrap();
        let m = Monitoring::new(&CancellationToken::new(), &config, 1, &env).await;
        let m = m.unwrap_or_else(|err| panic!("{name}={port}: {err}"));
        assert!(m.enabled());
        m.stop().await;
    }
}
