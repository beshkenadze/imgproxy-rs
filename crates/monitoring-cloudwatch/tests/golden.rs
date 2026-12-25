//! Replays the scenarios of `testdata/generator`, which recorded what the Go
//! backend sent.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_smithy_cbor::data::Type;
use aws_smithy_cbor::{Decoder, Encoder};
use flate2::read::GzDecoder;
use http::{HeaderMap, Request, Response};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use imgproxy_env::Env;
use imgproxy_monitoring_cloudwatch::{CloudWatch, Config};
use imgproxy_monitoring_stats::Stats;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

/// Everything here must finish long before that.
const LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct Recording {
    name: String,
    env: BTreeMap<String, String>,
    path: String,
    headers: BTreeMap<String, String>,
    scope: String,
    body: Value,
    status: u16,
    response: String,
    warnings: Vec<String>,
}

struct Received {
    path: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

/// Answers every request as the fake of the generator does.
async fn start_service(status: u16, code: &str) -> (String, mpsc::UnboundedReceiver<Received>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = mpsc::unbounded_channel();

    let mut answer = Encoder::new(Vec::new());
    if code.is_empty() {
        answer.map(0);
    } else {
        answer.map(2);
        answer
            .str("__type")
            .str(&format!("com.amazonaws.cloudwatch#{code}"));
        answer.str("message").str("no luck");
    }
    let answer = Bytes::from(answer.into_writer());

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (sender, answer) = (sender.clone(), answer.clone());
            let service = service_fn(move |req: Request<Incoming>| {
                let (sender, answer) = (sender.clone(), answer.clone());
                async move {
                    let path = format!("{} {}", req.method(), req.uri().path());
                    let headers = req.headers().clone();
                    let body = req.into_body().collect().await.unwrap().to_bytes().to_vec();
                    let _ = sender.send(Received {
                        path,
                        headers,
                        body,
                    });
                    Ok::<_, Infallible>(
                        Response::builder()
                            .status(status)
                            .header("smithy-protocol", "rpc-v2-cbor")
                            .header("content-type", "application/cbor")
                            .header("x-amzn-requestid", "id-1")
                            .body(Full::new(answer))
                            .unwrap(),
                    )
                }
            });
            let http = hyper::server::conn::http1::Builder::new();
            tokio::spawn(http.serve_connection(TokioIo::new(stream), service));
        }
    });

    (url, receiver)
}

fn decode(decoder: &mut Decoder) -> Value {
    match decoder.datatype().unwrap() {
        Type::Map | Type::MapIndef => {
            let len = decoder.map().unwrap();
            let mut map = Map::new();
            while len.map_or_else(|| !at_break(decoder), |len| (map.len() as u64) < len) {
                let key = decoder.string().unwrap();
                map.insert(key, decode(decoder));
            }
            Value::Object(map)
        }
        Type::Array | Type::ArrayIndef => {
            let len = decoder.list().unwrap();
            let mut list = Vec::new();
            while len.map_or_else(|| !at_break(decoder), |len| (list.len() as u64) < len) {
                list.push(decode(decoder));
            }
            Value::Array(list)
        }
        Type::String | Type::StringIndef => decoder.string().unwrap().into(),
        _ => decoder.double().unwrap().into(),
    }
}

fn at_break(decoder: &mut Decoder) -> bool {
    let at_break = decoder.datatype().unwrap() == Type::Break;
    if at_break {
        decoder.skip().unwrap();
    }
    at_break
}

/// The fixture has whole numbers as integers.
fn with_floats(value: &Value) -> Value {
    match value {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(list) => list.iter().map(with_floats).collect(),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), with_floats(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn environment(url: &str, extra: &BTreeMap<String, String>) -> Env {
    let mut env = Env::from_pairs([
        ("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("AWS_SECRET_ACCESS_KEY", "fake"),
        ("AWS_MAX_ATTEMPTS", "1"),
        ("AWS_CONFIG_FILE", "/nonexistent"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent"),
        ("AWS_ENDPOINT_URL_CLOUDWATCH", url),
    ]);
    for (name, value) in extra {
        env.insert(name, value);
    }
    env
}

fn new_stats() -> Arc<Stats> {
    let stats = Stats::new(4);
    stats.inc_requests_in_progress();
    stats.inc_requests_in_progress();
    stats.inc_images_in_progress();
    Arc::new(stats)
}

async fn replay(recording: Recording) {
    let name = &recording.name;
    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_max_level(tracing::Level::WARN)
        .without_time()
        .with_target(false)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (url, mut requests) = start_service(recording.status, &recording.response).await;
    let env = environment(&url, &recording.env);
    let mut config = Config::load_from_env(&env).unwrap();
    config.metrics_interval = Duration::from_millis(200);
    let cloudwatch = CloudWatch::new(&CancellationToken::new(), &config, new_stats(), &env)
        .await
        .unwrap()
        .unwrap();

    let received = timeout(LIMIT, requests.recv()).await.unwrap().unwrap();
    assert_eq!(received.path, recording.path, "{name}");

    let headers: BTreeMap<_, _> = [
        "content-type",
        "content-encoding",
        "accept",
        "smithy-protocol",
    ]
    .into_iter()
    .filter_map(|name| {
        let value = received.headers.get(name)?.to_str().unwrap();
        Some((name.to_owned(), value.to_owned()))
    })
    .collect();
    assert_eq!(headers, recording.headers, "{name}");

    let authorization = received.headers["authorization"].to_str().unwrap();
    let scope = authorization
        .split_once("Credential=")
        .and_then(|(_, rest)| rest.split_once(','))
        .and_then(|(credential, _)| credential.splitn(3, '/').nth(2));
    assert_eq!(scope, Some(recording.scope.as_str()), "{name}");

    let mut body = received.body;
    if headers.contains_key("content-encoding") {
        let mut plain = Vec::new();
        GzDecoder::new(body.as_slice())
            .read_to_end(&mut plain)
            .unwrap();
        body = plain;
    }
    let body = decode(&mut Decoder::new(&body));
    assert_eq!(body, with_floats(&recording.body), "{name}");

    let expected: String = recording
        .warnings
        .iter()
        .map(|warning| {
            let warning = warning.replace("exceeded maximum number of attempts, 1, ", "");
            format!(" {warning}\n")
        })
        .collect();
    let warnings = || String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    timeout(LIMIT, async {
        while warnings().len() < expected.len() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    cloudwatch.stop().await;
    assert_eq!(warnings(), expected, "{name}");
}

#[tokio::test]
async fn requests_match_go() {
    let recordings: Vec<Recording> =
        serde_json::from_str(include_str!("../testdata/requests.json")).unwrap();
    assert_eq!(recordings.len(), 6);
    for recording in recordings {
        replay(recording).await;
    }
}

#[tokio::test]
async fn sends_again_until_stopped() {
    let (url, mut requests) = start_service(200, "").await;
    let env = environment(&url, &BTreeMap::new());
    let config = Config {
        service_name: "svc".to_owned(),
        metrics_interval: Duration::from_millis(20),
        ..Config::default()
    };
    let cloudwatch = CloudWatch::new(&CancellationToken::new(), &config, new_stats(), &env)
        .await
        .unwrap()
        .unwrap();
    for _ in 0..3 {
        timeout(LIMIT, requests.recv()).await.unwrap().unwrap();
    }

    cloudwatch.stop().await;
    sleep(Duration::from_millis(100)).await;
    while requests.try_recv().is_ok() {}
    sleep(Duration::from_millis(100)).await;
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn disabled_by_default() {
    let env = Env::default();
    let config = Config::load_from_env(&env).unwrap();
    assert_eq!(config.namespace, "imgproxy");
    assert_eq!(config.metrics_interval, Duration::from_secs(10));
    let cloudwatch = CloudWatch::new(&CancellationToken::new(), &config, new_stats(), &env)
        .await
        .unwrap();
    assert!(cloudwatch.is_none());
}
