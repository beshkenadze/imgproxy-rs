//! Replays the scenarios of `testdata/generator`, which recorded what the Go
//! backend sent, and compares the traces, the headers and the metrics.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use imgproxy_base::errctx::Error;
use imgproxy_env::Env;
use imgproxy_monitoring_datadog::{Config, Datadog, Span};
use imgproxy_monitoring_stats::Stats;
use imgproxy_options::Options;
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::net::{TcpListener, UdpSocket};
use tokio::time::timeout;

/// Everything here must finish long before that.
const LIMIT: Duration = Duration::from_secs(20);

type Strings = BTreeMap<String, String>;

type Requests = Vec<(Strings, Vec<u8>)>;

struct Agent {
    port: u16,
    requests: Arc<Mutex<Requests>>,
}

impl Agent {
    /// Answers with the status codes in turn, then with `answer`.
    async fn start(answer: &str, statuses: &[u16]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        let answer = Bytes::from(answer.to_owned());
        let statuses = Arc::new(Mutex::new(statuses.to_vec()));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (recorded, answer) = (Arc::clone(&recorded), answer.clone());
                let statuses = Arc::clone(&statuses);
                let service = service_fn(move |req: Request<Incoming>| {
                    let (recorded, answer) = (Arc::clone(&recorded), answer.clone());
                    let statuses = Arc::clone(&statuses);
                    async move {
                        assert_eq!(req.method(), "POST");
                        assert_eq!(req.uri().path(), "/v0.4/traces");
                        let headers = to_strings(req.headers());
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        recorded.lock().unwrap().push((headers, body.to_vec()));

                        let mut statuses = statuses.lock().unwrap();
                        let mut res = Response::new(Full::new(answer));
                        if !statuses.is_empty() {
                            *res.status_mut() = StatusCode::from_u16(statuses.remove(0)).unwrap();
                        }
                        Ok::<_, Infallible>(res)
                    }
                });
                let http = hyper::server::conn::http1::Builder::new();
                tokio::spawn(http.serve_connection(TokioIo::new(stream), service));
            }
        });

        Self { port, requests }
    }

    fn requests(&self) -> Requests {
        self.requests.lock().unwrap().clone()
    }

    fn traces(&self) -> Vec<Value> {
        self.requests()
            .iter()
            .flat_map(|(_, body)| match decode(body).0 {
                Value::Array(traces) => traces,
                _ => panic!("not an array"),
            })
            .collect()
    }
}

fn to_strings(headers: &HeaderMap) -> Strings {
    let text = |v: &HeaderValue| String::from_utf8(v.as_bytes().to_vec()).unwrap();
    headers
        .iter()
        .map(|(k, v)| (k.to_string(), text(v)))
        .collect()
}

/// Decodes msgpack. Also returns the keys of all maps in their order.
fn decode(body: &[u8]) -> (Value, Vec<String>) {
    fn take<'a>(data: &mut &'a [u8], len: usize) -> &'a [u8] {
        let (head, tail) = data.split_at(len);
        *data = tail;
        head
    }
    fn uint(data: &mut &[u8], len: usize) -> u64 {
        take(data, len)
            .iter()
            .fold(0, |n, byte| n << 8 | u64::from(*byte))
    }
    fn read(data: &mut &[u8], keys: &mut Vec<String>) -> Value {
        let marker = uint(data, 1) as u8;
        match marker {
            0..=0x7f => json!(marker),
            0x80..=0x8f => map(data, usize::from(marker & 15), keys),
            0x90..=0x9f => array(data, usize::from(marker & 15), keys),
            0xa0..=0xbf => string(data, usize::from(marker & 31)),
            0xcb => json!(f64::from_bits(uint(data, 8))),
            0xcc..=0xcf => json!(uint(data, 1 << (marker - 0xcc))),
            0xd2 => json!(uint(data, 4) as i32),
            0xd3 => json!(uint(data, 8) as i64),
            0xd9..=0xdb => {
                let len = uint(data, 1 << (marker - 0xd9)) as usize;
                string(data, len)
            }
            0xdc | 0xdd => {
                let len = uint(data, 2 << (marker - 0xdc)) as usize;
                array(data, len, keys)
            }
            0xde | 0xdf => {
                let len = uint(data, 2 << (marker - 0xde)) as usize;
                map(data, len, keys)
            }
            _ => panic!("unexpected marker {marker:#x}"),
        }
    }
    fn string(data: &mut &[u8], len: usize) -> Value {
        json!(std::str::from_utf8(take(data, len)).unwrap())
    }
    fn array(data: &mut &[u8], len: usize, keys: &mut Vec<String>) -> Value {
        (0..len).map(|_| read(data, keys)).collect()
    }
    fn map(data: &mut &[u8], len: usize, keys: &mut Vec<String>) -> Value {
        let mut res = Map::new();
        for _ in 0..len {
            let Value::String(key) = read(data, keys) else {
                panic!("the key is not a string");
            };
            keys.push(key.clone());
            let value = read(data, keys);
            assert!(res.insert(key, value).is_none());
        }
        res.into()
    }

    let mut data = body;
    let mut keys = Vec::new();
    let value = read(&mut data, &mut keys);
    assert!(data.is_empty());
    (value, keys)
}

async fn start(agent: &Agent, env: &[(&str, &str)]) -> Datadog {
    let port = agent.port.to_string();
    let mut all = Env::from_pairs([
        ("IMGPROXY_DATADOG_ENABLE", "true"),
        ("IMGPROXY_DATADOG_PROPAGATE_EXTERNAL", "true"),
        ("DD_AGENT_HOST", "127.0.0.1"),
        ("DD_TRACE_AGENT_PORT", &*port),
        // The local host never goes through a proxy.
        ("HTTP_PROXY", "http://127.0.0.1:1"),
    ]);
    for (key, value) in env {
        all.insert(*key, *value);
    }
    let mut config = Config::load_from_env(&all).unwrap();
    config.validate().unwrap();
    config.metrics_interval = Duration::from_millis(100);
    let stats = Arc::new(Stats::new(4));
    stats.inc_requests_in_progress();
    stats.inc_images_in_progress();
    Datadog::new(&config, stats, &all).await.unwrap().unwrap()
}

const URI: &str = "/insecure/plain/a.jpg?q=1";

fn start_request(dd: &Datadog, headers: &Strings) -> Option<Span> {
    let mut req = Request::get(URI).body(()).unwrap();
    for (key, value) in headers {
        req.headers_mut().insert(
            HeaderName::from_bytes(key.as_bytes()).unwrap(),
            HeaderValue::from_bytes(value.as_bytes()).unwrap(),
        );
    }
    dd.start_request(&req, URI)
}

fn value<T: Send + Sync + 'static>(value: T) -> imgproxy_meta::Value {
    Arc::new(value)
}

fn scenario(dd: &Datadog, headers: &Strings) -> Strings {
    let mut out = HeaderMap::new();
    let Some(root) = start_request(dd, headers) else {
        return Strings::new();
    };

    let meta = BTreeMap::from([(
        "imgproxy.source_image_url".to_owned(),
        value("http://example.com/a.jpg".to_owned()),
    )]);
    let span = dd.start_span(&root, "Downloading image", &meta);
    dd.inject_headers(&span, &mut out);
    dd.send_error(&span, "download", &Error::text("not found"));
    dd.finish(&span);

    dd.write_header(&root, 404);
    dd.set_metadata(&root, "imgproxy.request_id", &value("first".to_owned()));
    dd.set_metadata(&root, "imgproxy.request_id", &value("id".to_owned()));
    dd.set_metadata(&root, "", &value("no key".to_owned()));
    let options = Options::new();
    options.set("width", 10_i64);
    options.set("dpr", 1.5);
    options.set("enlarge", true);
    options.set("strip", false);
    options.set("format", "stringer".to_owned());
    options.set(
        "formats",
        vec!["stringer".to_owned(), "stringer".to_owned()],
    );
    options.set("sigmas", vec![1.0, 2.5]);
    options.set("names", vec!["a b".to_owned(), "c".to_owned()]);
    dd.set_metadata(&root, "imgproxy.options", &value(options.map()));
    dd.finish(&root);
    dd.finish(&root);
    dd.set_metadata(&root, "imgproxy.late", &value("x".to_owned()));
    to_strings(&out)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/testdata/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn strings(value: &Value) -> Strings {
    let own = |(k, v): (&String, &Value)| (k.clone(), v.as_str().unwrap().to_owned());
    value.as_object().into_iter().flatten().map(own).collect()
}

/// Hides the random IDs, like the generator.
fn hide_ids(input: &Strings, out: &Strings) -> Strings {
    let ids = Regex::new("[0-9a-f]{16,32}|[0-9]{12,20}").unwrap();
    let randoms = Regex::new("rv:[0-9a-f]{14}").unwrap();
    let known: Vec<&str> = input
        .values()
        .flat_map(|v| ids.find_iter(v))
        .map(|m| m.as_str())
        .collect();
    let hide = |v: &String| {
        let v = if input.is_empty() {
            randoms.replace_all(v, "rv:<>")
        } else {
            v.into()
        };
        ids.replace_all(&v, |id: &regex::Captures<'_>| {
            let id = &id[0];
            let is_known = known.iter().any(|k| k.ends_with(id) || id.ends_with(k));
            if is_known { id } else { "<>" }.to_owned()
        })
        .into_owned()
    };
    out.iter().map(|(k, v)| (k.clone(), hide(v))).collect()
}

fn sorted(s: &str, separator: &str) -> String {
    let mut parts: Vec<&str> = s.split(separator).collect();
    parts.sort_unstable();
    parts.join(separator)
}

/// Go writes the parts of these headers in a random order.
fn sort_parts(headers: Strings) -> Strings {
    let sort = |(key, value): (String, String)| {
        let value = match &*key {
            "x-datadog-tags" | "baggage" => sorted(&value, ","),
            "tracestate" => sort_tracestate(&value),
            _ => value,
        };
        (key, value)
    };
    headers.into_iter().map(sort).collect()
}

fn sort_tracestate(value: &str) -> String {
    match value.split_once(',') {
        Some((dd, rest)) if dd.starts_with("dd=") => format!("{},{rest}", sorted(dd, ";")),
        None if value.starts_with("dd=") => sorted(value, ";"),
        _ => value.to_owned(),
    }
}

/// The IDs that the headers have.
fn known_ids(input: &Strings) -> Vec<u64> {
    let ids = Regex::new("[0-9a-f]{16}|[0-9]{12,20}|-1$").unwrap();
    let mut res = vec![0];
    for value in input.values() {
        for id in ids.find_iter(&value.to_lowercase()) {
            let id = id.as_str();
            res.extend(u64::from_str_radix(id, 16));
            res.extend(id.parse::<u64>());
            res.extend(id.parse::<i64>().map(|id| id as u64));
        }
    }
    res
}

/// Removes what differs in each run and what is known to differ from Go.
fn normalize(traces: &mut [Value], input: &Strings) {
    let known = known_ids(input);
    let mut random = Vec::new();

    let spans = traces.iter_mut().flat_map(|t| t.as_array_mut().unwrap());
    for span in spans {
        let span = span.as_object_mut().unwrap();
        for key in ["start", "duration"] {
            assert!(span.remove(key).unwrap().as_u64().unwrap() > 0);
        }
        for key in ["trace_id", "span_id", "parent_id"] {
            let id = span[key].as_u64().unwrap();
            if !known.contains(&id) {
                let number = random.iter().position(|v| *v == id).unwrap_or_else(|| {
                    random.push(id);
                    random.len() - 1
                });
                span[key] = json!(format!("random {number}"));
            }
        }

        let metrics = span["metrics"].as_object_mut().unwrap();
        assert!(metrics.remove("process_id").unwrap().as_f64().unwrap() > 1.0);
        for metric in metrics.values_mut() {
            *metric = json!(metric.as_f64().unwrap());
        }

        let meta = span["meta"].as_object_mut().unwrap();
        assert_eq!(
            meta.remove("runtime-id").unwrap().as_str().unwrap().len(),
            36
        );
        assert!(meta.remove("language").is_some());
        meta.remove("error.handling_stack");
        for (key, value) in meta.iter_mut() {
            let text = value.as_str().unwrap();
            let text = match &**key {
                "error.stack" => {
                    assert!(!text.is_empty());
                    "<>"
                }
                "error.type" => text.split(" (").next().unwrap(),
                "_dd.tags.process" => {
                    assert!(text.starts_with("entrypoint.basedir:") && text.ends_with(":true"));
                    "<>"
                }
                "_dd.p.tid" if text.ends_with("00000000") => "<>",
                "tracestate" => &sort_tracestate(text),
                _ => text,
            };
            *value = json!(text);
        }
    }
}

#[track_caller]
fn assert_same(name: &str, got: &Value, want: &Value) {
    let got = serde_json::to_string_pretty(got).unwrap();
    let want = serde_json::to_string_pretty(want).unwrap();
    let diff = got.lines().zip(want.lines()).position(|(g, w)| g != w);
    if let Some(i) = diff {
        let context = |text: &str| {
            let lines: Vec<&str> = text.lines().skip(i.saturating_sub(5)).take(12).collect();
            lines.join("\n")
        };
        panic!("{name}\nGOT\n{}\nWANT\n{}", context(&got), context(&want));
    }
    assert_eq!(got.len(), want.len(), "{name}");
}

#[tokio::test]
async fn sends_same_traces_as_go() {
    let recordings: Vec<Value> = serde_json::from_slice(&fixture("traces.json")).unwrap();
    assert_eq!(recordings.len(), 49);

    for want in recordings {
        let name = want["name"].as_str().unwrap();
        let input = strings(&want["in"]);
        let env = strings(&want["env"]);
        let env: Vec<_> = env.iter().map(|(k, v)| (&**k, &**v)).collect();

        let agent = Agent::start("{}", &[]).await;
        let dd = start(&agent, &env).await;
        let out = scenario(&dd, &input);
        timeout(LIMIT, dd.stop()).await.unwrap();

        assert_eq!(
            sort_parts(hide_ids(&input, &out)),
            sort_parts(strings(&want["out"])),
            "{name}"
        );

        let mut got = agent.traces();
        let mut want_traces = want["traces"].as_array().unwrap().clone();
        normalize(&mut got, &input);
        normalize(&mut want_traces, &input);
        assert_same(name, &got.into(), &want_traces.into());

        if want["headers"].is_object() {
            compare_headers(&agent.requests()[0].0, strings(&want["headers"]));
        }
        if name == "default" {
            compare_layout(&agent.requests()[0].1);
        }
    }
}

fn compare_headers(got: &Strings, mut want: Strings) {
    let mut got = got.clone();
    for headers in [&mut got, &mut want] {
        assert_eq!(headers.remove("idempotency-key").unwrap().len(), 32);
        assert!(headers.remove("content-length").is_some());
    }
    // A known difference: Go also sends the headers of its HTTP client.
    assert_eq!(want.remove("accept-encoding").unwrap(), "gzip");
    assert_eq!(want.remove("user-agent").unwrap(), "Go-http-client/1.1");
    assert_eq!(got.remove("accept").unwrap(), "*/*");
    assert!(got.remove("host").unwrap().starts_with("127.0.0.1:"));
    assert_eq!(got.remove("datadog-meta-lang").unwrap(), "rust");
    let version = got.remove("datadog-meta-tracer-version").unwrap();
    assert_eq!(version, imgproxy_base::VERSION);
    want.retain(|key, _| !key.starts_with("datadog-meta-"));
    // Only on Linux.
    got.remove("datadog-container-id");
    got.remove("datadog-entity-id");
    assert_eq!(got, want);
}

/// The agent decodes the body by names, but the order is also the same.
fn compare_layout(body: &[u8]) {
    let (_, got) = decode(body);
    let (_, want) = decode(&fixture("traces.msgpack"));
    let layout = |keys: Vec<String>| -> Vec<String> {
        let is_tag = |key: &str| key.contains(['.', '-']) || key.starts_with('_');
        let tags = ["language", "version", "env", "process_id"];
        keys.into_iter()
            .filter(|key| !is_tag(key) && !tags.contains(&&**key))
            .collect()
    };
    assert_eq!(layout(got), layout(want));
}

async fn wait_for(agent: &Agent, count: usize) {
    let wait = async {
        while agent.requests().len() < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The answer is on its way.
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    timeout(LIMIT, wait).await.unwrap();
}

#[tokio::test]
async fn uses_rates_of_agent() {
    let recordings: Vec<Value> = serde_json::from_slice(&fixture("rates.json")).unwrap();
    for want in recordings {
        let name = want["name"].as_str().unwrap();
        let agent = Agent::start(name, &[]).await;
        let dd = start(&agent, &[("DD_ENV", "prod")]).await;

        dd.finish(&start_request(&dd, &Strings::new()).unwrap());
        wait_for(&agent, 1).await;
        let span = start_request(&dd, &Strings::new()).unwrap();
        let mut out = HeaderMap::new();
        dd.inject_headers(&span, &mut out);
        dd.finish(&span);
        timeout(LIMIT, dd.stop()).await.unwrap();

        // The decision depends on the random trace ID.
        let out = to_strings(&out);
        let is_kept = out["x-datadog-sampling-priority"] == "1";
        let has_state = out["tracestate"].contains(",ot=rv:");
        assert_eq!(has_state, name.contains("0.5"), "{name}");

        let mut got = agent.traces();
        let mut want = want["traces"].as_array().unwrap().clone();
        normalize(&mut got, &Strings::new());
        normalize(&mut want, &Strings::new());
        if has_state && !is_kept {
            let span = &mut want[1][0];
            span["meta"].as_object_mut().unwrap().remove("_dd.p.dm");
            span["metrics"]["_sampling_priority_v1"] = json!(0.0);
        }
        assert_same(name, &got.into(), &want.into());
    }
}

#[tokio::test]
async fn retries_requests() {
    let agent = Agent::start("{}", &[500, 404]).await;
    let env = [
        ("DD_TRACE_SEND_RETRIES", "2"),
        ("DD_TRACE_STARTUP_LOGS", "false"),
    ];
    let dd = start(&agent, &env).await;
    scenario(&dd, &Strings::new());
    timeout(LIMIT, dd.stop()).await.unwrap();

    let bodies: Vec<_> = agent.requests().into_iter().map(|r| r.1).collect();
    assert_eq!(bodies.len(), 3);
    assert!(bodies.iter().all(|body| *body == bodies[0]));

    // Without retries the traces are lost.
    let agent = Agent::start("{}", &[500]).await;
    let dd = start(&agent, &[]).await;
    scenario(&dd, &Strings::new());
    timeout(LIMIT, dd.stop()).await.unwrap();
    assert_eq!(agent.requests().len(), 1);
}

#[tokio::test]
async fn checks_agent_at_start() {
    let agent = Agent::start("{}", &[]).await;
    let dd = start(&agent, &[("DD_TRACE_STARTUP_LOGS", "true")]).await;
    timeout(LIMIT, dd.stop()).await.unwrap();

    let requests = agent.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0["x-datadog-trace-count"], "0");
    assert_eq!(requests[0].1, [0x90]);
}

#[tokio::test]
async fn sends_late_spans_in_new_chunk() {
    let agent = Agent::start("{}", &[]).await;
    let dd = start(&agent, &[]).await;
    let root = start_request(&dd, &Strings::new()).unwrap();
    let span = dd.start_span(&root, "Open", &BTreeMap::new());
    dd.finish(&root);
    dd.finish(&span);
    dd.finish(&dd.start_span(&root, "Late", &BTreeMap::new()));
    timeout(LIMIT, dd.stop()).await.unwrap();

    let traces = agent.traces();
    let names = |trace: &Value| -> Vec<String> {
        let name = |span: &Value| span["name"].as_str().unwrap().to_owned();
        trace.as_array().unwrap().iter().map(name).collect()
    };
    assert_eq!(names(&traces[0]), ["request", "open"]);
    assert_eq!(names(&traces[1]), ["late"]);
    assert_eq!(traces[1][0]["meta"]["_dd.sdk.otlp_export"], "false");
}

/// The duration covers the work that follows the start time.
#[tokio::test]
async fn duration_begins_at_start_time() {
    let tags: Vec<String> = (0..50_000).map(|i| format!("tag{i}:v")).collect();
    let agent = Agent::start("{}", &[]).await;
    let dd = start(&agent, &[("DD_TAGS", &tags.join(","))]).await;
    let root = start_request(&dd, &Strings::new()).unwrap();
    let end = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    dd.finish(&root);
    timeout(LIMIT, dd.stop()).await.unwrap();

    let span = &agent.traces()[0][0];
    let get = |key: &str| u128::from(span[key].as_u64().unwrap());
    // The two clocks have different resolutions.
    let resolution = 1_000_000;
    assert!(get("start") + get("duration") + resolution >= end.as_nanos());
}

#[tokio::test]
async fn sends_same_metrics_as_go() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port().to_string();
    let agent = Agent::start("{}", &[]).await;
    let env = [
        ("IMGPROXY_DATADOG_ENABLE_ADDITIONAL_METRICS", "true"),
        ("DD_DOGSTATSD_PORT", &*port),
        ("DD_ENV", "prod"),
        ("DD_SERVICE", "my-service"),
        ("DD_VERSION", "7"),
        ("DD_ENTITY_ID", "pod"),
        ("DD_EXTERNAL_ENV", "it-|false"),
        ("DD_CARDINALITY", "Low"),
        // The container of the test.
        ("DD_ORIGIN_DETECTION_ENABLED", "false"),
    ];
    let dd = start(&agent, &env).await;

    let mut buf = vec![0; 65536];
    let len = timeout(LIMIT, socket.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    timeout(LIMIT, dd.stop()).await.unwrap();

    let text = std::str::from_utf8(&buf[..len]).unwrap();
    assert!(text.ends_with('\n'));
    let mut got: Vec<&str> = text.lines().collect();
    got.sort_unstable();
    let want = String::from_utf8(fixture("statsd.txt")).unwrap();
    assert_eq!(got, want.lines().collect::<Vec<_>>());
}
