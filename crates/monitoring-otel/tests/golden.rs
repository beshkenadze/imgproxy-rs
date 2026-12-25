//! Replays the scenario of `testdata/generator`, which recorded what the Go
//! backend sent, and compares the messages.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Collector, LIMIT, Recorded};
use http::{HeaderMap, HeaderName, Request};
use imgproxy_base::errctx::Error;
use imgproxy_env::Env;
use imgproxy_monitoring_otel::{Config, LogAttr, LogValue, Otel};
use imgproxy_monitoring_stats::Stats;
use imgproxy_options::Options;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue};
use opentelemetry_proto::tonic::metrics::v1::metric::Data;
use opentelemetry_proto::tonic::metrics::v1::{HistogramDataPoint, number_data_point};
use opentelemetry_proto::tonic::resource::v1::Resource;
use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

async fn start(pairs: &[(&str, &str)]) -> Otel {
    let mut env = Env::from_pairs([
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "true"),
        ("AWS_EC2_METADATA_DISABLED", "true"),
    ]);
    for (key, value) in pairs {
        env.insert(*key, *value);
    }
    let config = Config::load_from_env(&env).unwrap();
    let stats = Arc::new(Stats::new(4));
    stats.inc_requests_in_progress();
    stats.inc_images_in_progress();
    timeout(LIMIT, Otel::new(&config, stats, 0, &env))
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

const URI: &str = "/insecure/plain/a.jpg?q=1";

fn request(headers: &[(&str, &str)]) -> Request<()> {
    let mut req = Request::get(URI);
    for (key, value) in headers {
        req = req.header(*key, *value);
    }
    req.body(()).unwrap()
}

fn value<T: Send + Sync + 'static>(value: T) -> imgproxy_meta::Value {
    Arc::new(value)
}

fn attr(key: &'static str, value: LogValue) -> LogAttr {
    (key.into(), value)
}

/// Returns how long the requests took.
fn scenario(o: &Otel) -> Duration {
    let started = Instant::now();
    let req = request(&[
        ("host", "example.com:8080"),
        ("user-agent", "agent/1.0"),
        ("x-forwarded-for", "1.2.3.4, 5.6.7.8"),
        ("authorization", "Basic dXNlcjpzZWNyZXQ="),
        (
            "traceparent",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        ),
        ("tracestate", "a=b"),
    ]);
    let root = o.start_request(&req, URI, "10.0.0.1:1234");

    let meta = BTreeMap::from([(
        "imgproxy.source_image_url".to_owned(),
        value("http://example.com/a.jpg?long=0123456789".to_owned()),
    )]);
    let span = o.start_span(&root, "Downloading image", &meta);
    o.send_error(Some(&span), "download", &Error::text("not found"));
    o.finish(&span);

    o.write_header(&root, 404);
    o.set_metadata(&root, "imgproxy.request_id", &value("first".to_owned()));
    o.set_metadata(&root, "imgproxy.request_id", &value("id".to_owned()));
    o.set_metadata(&root, "", &value("no key".to_owned()));
    let options = Options::new();
    options.set("width", 10_i64);
    options.set("dpr", 1.5);
    options.set("enlarge", true);
    options.set("format", "stringer".to_owned());
    o.set_metadata(&root, "imgproxy.options", &value(options.map()));
    o.finish(&root);

    let root = o.start_request(&request(&[]), URI, "[::1]:80");
    let err = Error::text("the message is lost");
    o.send_error(Some(&root), "processing", &err);
    o.write_header(&root, 500);
    o.finish(&root);

    let root = o.start_request(&request(&[]), URI, "[::1]:80");
    o.write_header(&root, 299);
    o.finish(&root);
    let elapsed = started.elapsed();

    let sink = o.log_sink().unwrap();
    let now = SystemTime::now();
    assert!(!sink.enabled(-4) && sink.enabled(0));

    let error = |message: &str| LogValue::Error(message.to_owned());
    let attrs = vec![
        attr("string", LogValue::String("0123456789".to_owned())),
        attr("int", LogValue::Int(-1)),
        attr("uint", LogValue::Uint(1 << 63)),
        attr("float", LogValue::Float(1.5)),
        attr("bool", LogValue::Bool(true)),
        attr("duration", LogValue::Duration(Duration::from_millis(1500))),
        attr("time", LogValue::Time(UNIX_EPOCH + Duration::new(1, 5))),
        attr(
            "group",
            LogValue::Group(vec![
                attr("a", LogValue::Int(1)),
                attr("error", error("in group")),
            ]),
        ),
        attr("", LogValue::Group(vec![attr("inline", LogValue::Int(1))])),
        attr("string", LogValue::String("again".to_owned())),
    ];
    sink.emit(now, 0, "message", attrs);
    sink.emit(now, 4, "warning", vec![attr("error", error("failure"))]);
    let inner = LogValue::Group(vec![attr("c", LogValue::Int(3))]);
    let outer = LogValue::Group(vec![attr("b", LogValue::Int(2)), attr("inner", inner)]);
    let attrs = vec![attr("a", LogValue::Int(1)), attr("outer", outer)];
    sink.emit(now, 8, "grouped", attrs);
    let attrs = vec![attr("a", LogValue::Int(1))];
    sink.emit(now, 8, "no attributes", attrs);
    sink.emit(now, 16, "critical", Vec::new());
    elapsed
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/testdata/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Concatenated messages merge into one.
fn body(requests: Vec<Recorded>) -> Vec<u8> {
    requests.into_iter().flat_map(|r| r.body).collect()
}

fn assert_same(got: &impl std::fmt::Debug, want: &impl std::fmt::Debug) {
    let (got, want) = (format!("{got:#?}"), format!("{want:#?}"));
    let context = |text: &str, i: usize| {
        let lines: Vec<&str> = text.lines().skip(i.saturating_sub(25)).take(30).collect();
        lines.join("\n")
    };
    let diff = got.lines().zip(want.lines()).position(|(g, w)| g != w);
    if let Some(i) = diff {
        panic!("GOT\n{}\n\nWANT\n{}", context(&got, i), context(&want, i));
    }
    assert_eq!(got.len(), want.len());
}

fn text(value: &str) -> Option<AnyValue> {
    Some(AnyValue {
        value: Some(Value::StringValue(value.to_owned())),
    })
}

fn normalize_attrs(attrs: &mut [KeyValue]) {
    for kv in attrs.iter_mut() {
        match kv.key.as_str() {
            // The type has another name in Rust, the stack is another one.
            "exception.type" => {
                let Some(Value::StringValue(s)) = kv.value.take().and_then(|v| v.value) else {
                    panic!("not a string");
                };
                kv.value = text(s.split(" (").next().unwrap());
            }
            "exception.stacktrace" => kv.value = text("X"),
            _ => {}
        }
    }
    attrs.sort_by(|a, b| a.key.cmp(&b.key));
}

fn normalize_resource(resource: &mut Option<Resource>) {
    let attrs = &mut resource.as_mut().unwrap().attributes;
    attrs.retain(|kv| {
        !matches!(
            kv.key.as_str(),
            "telemetry.sdk.language" | "telemetry.sdk.version"
        )
    });
    normalize_attrs(attrs);
}

fn traces(body: &[u8]) -> ExportTraceServiceRequest {
    let mut req = ExportTraceServiceRequest::decode(body).unwrap();
    for rs in &mut req.resource_spans {
        normalize_resource(&mut rs.resource);
        for ss in &mut rs.scope_spans {
            // Replaces the ids with the number of the span.
            let mut ids: Vec<Vec<u8>> = ss.spans.iter().map(|s| s.span_id.clone()).collect();
            ids.push(vec![0xb7, 0xad, 0x6b, 0x71, 0x69, 0x20, 0x33, 0x31]);
            let number = |id: &[u8]| ids.iter().position(|i| i == id).map(|i| vec![i as u8]);
            for span in &mut ss.spans {
                span.span_id = number(&span.span_id).unwrap();
                if !span.parent_span_id.is_empty() {
                    span.parent_span_id = number(&span.parent_span_id).unwrap();
                }
                assert_eq!(span.trace_id.len(), 16);
                if span.trace_id[0] != 0x0a || span.parent_span_id.is_empty() {
                    span.trace_id.clear();
                }
                assert!(span.start_time_unix_nano <= span.end_time_unix_nano);
                (span.start_time_unix_nano, span.end_time_unix_nano) = (0, 0);
                normalize_attrs(&mut span.attributes);
                for event in &mut span.events {
                    event.time_unix_nano = 0;
                    normalize_attrs(&mut event.attributes);
                }
            }
        }
    }
    req
}

/// The distribution depends on the load of the machine, but no value is longer
/// than `limit`, and the buckets agree with the values.
fn check_durations(p: &HistogramDataPoint, limit: Duration) {
    let (sum, min, max) = (p.sum.unwrap(), p.min.unwrap(), p.max.unwrap());
    assert!(0.0 < min && min <= max, "{p:?}");
    assert!(max <= limit.as_secs_f64(), "{limit:?} {p:?}");

    let count = p.count as f64;
    let sums = min * count * 0.999..=max * count * 1.001;
    assert!(sums.contains(&sum), "{p:?}");

    assert_eq!(p.bucket_counts.len(), p.explicit_bounds.len() + 1);
    assert_eq!(p.bucket_counts.iter().sum::<u64>(), p.count);
    let bucket = |value: f64| p.explicit_bounds.partition_point(|bound| *bound < value);
    let used = |count: &u64| *count > 0;
    assert_eq!(p.bucket_counts.iter().position(used), Some(bucket(min)));
    assert_eq!(p.bucket_counts.iter().rposition(used), Some(bucket(max)));
}

fn metrics(body: &[u8], limit: Duration) -> ExportMetricsServiceRequest {
    let mut req = ExportMetricsServiceRequest::decode(body).unwrap();
    for rm in &mut req.resource_metrics {
        normalize_resource(&mut rm.resource);
        for sm in &mut rm.scope_metrics {
            // The memory of the process: only on Linux. Go: not ported.
            sm.metrics
                .retain(|m| !m.name.starts_with("go_") && !m.name.starts_with("process_"));
            sm.metrics.sort_by(|a, b| a.name.cmp(&b.name));
            for metric in &mut sm.metrics {
                let is_vips = metric.name.starts_with("vips_");
                match metric.data.as_mut().unwrap() {
                    Data::Gauge(gauge) => {
                        for p in &mut gauge.data_points {
                            // The SDK of Rust also sets the start of a gauge.
                            (p.start_time_unix_nano, p.time_unix_nano) = (0, 0);
                            if is_vips {
                                p.value = Some(number_data_point::Value::AsDouble(0.0));
                            }
                        }
                    }
                    Data::Sum(sum) => {
                        for p in &mut sum.data_points {
                            (p.start_time_unix_nano, p.time_unix_nano) = (0, 0);
                            p.exemplars.clear();
                        }
                        sum.data_points
                            .sort_by_key(|p| format!("{:?}", p.attributes));
                    }
                    Data::Histogram(histogram) => {
                        for p in &mut histogram.data_points {
                            (p.start_time_unix_nano, p.time_unix_nano) = (0, 0);
                            check_durations(p, limit);
                            (p.sum, p.min, p.max) = (None, None, None);
                            p.bucket_counts.fill(0);
                            p.exemplars.clear();
                        }
                    }
                    data => panic!("unexpected {data:?}"),
                }
            }
        }
    }
    req
}

fn logs(body: &[u8]) -> ExportLogsServiceRequest {
    let mut req = ExportLogsServiceRequest::decode(body).unwrap();
    // The flush of the critical log may split the batch.
    let mut rest = req.resource_logs.split_off(1);
    let first = &mut req.resource_logs[0];
    for rl in &mut rest {
        first.scope_logs[0]
            .log_records
            .append(&mut rl.scope_logs[0].log_records);
    }
    normalize_resource(&mut first.resource);
    for record in &mut first.scope_logs[0].log_records {
        assert!(record.time_unix_nano > 0 && record.observed_time_unix_nano > 0);
        (record.time_unix_nano, record.observed_time_unix_nano) = (0, 0);
        // Not ported.
        record.attributes.retain(|kv| kv.key != "exception.type");
        normalize_attrs(&mut record.attributes);
        for kv in &mut record.attributes {
            if let Some(Value::KvlistValue(list)) = kv.value.as_mut().and_then(|v| v.value.as_mut())
            {
                normalize_attrs(&mut list.values);
            }
        }
    }
    req
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_what_go_sends() {
    let wire: serde_json::Value = serde_json::from_slice(&fixture("wire.json")).unwrap();

    for protocol in ["http/protobuf", "grpc"] {
        let collector = Collector::start().await;
        let o = start(&[
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE_METRICS", "true"),
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE_LOGS", "true"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", protocol),
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                &format!("http://{}", collector.addr),
            ),
            ("OTEL_EXPORTER_OTLP_HEADERS", "X-Key=a%20b"),
            ("OTEL_EXPORTER_OTLP_COMPRESSION", "gzip"),
            (
                "OTEL_RESOURCE_ATTRIBUTES",
                "deployment.environment=te%20st,service.name=ignored",
            ),
            ("OTEL_SPAN_ATTRIBUTE_VALUE_LENGTH_LIMIT", "24"),
            ("OTEL_LOGRECORD_ATTRIBUTE_VALUE_LENGTH_LIMIT", "8"),
        ])
        .await;
        let elapsed = scenario(&o);
        timeout(LIMIT, o.stop()).await.unwrap();

        for (path, want) in wire[protocol].as_object().unwrap() {
            let requests = collector.requests(path);
            assert!(!requests.is_empty(), "{path}");
            for name in ["content-type", "content-encoding", "x-key"] {
                assert_eq!(
                    requests[0].headers.get(name).map(String::as_str),
                    want["headers"][name].as_str(),
                    "{path} {name}"
                );
            }

            let got = body(requests);
            let path = path.to_lowercase();
            if path.contains("trace") {
                assert_same(&traces(&got), &traces(&fixture("traces.bin")));
            } else if path.contains("metrics") {
                let want = metrics(&fixture("metrics.bin"), Duration::from_secs(5));
                assert_same(&metrics(&got, elapsed), &want);
            } else {
                assert_same(&logs(&got), &logs(&fixture("logs.bin")));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn propagates_like_go() {
    let cases: serde_json::Value = serde_json::from_slice(&fixture("propagation.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let map = |key: &str| -> Vec<(String, String)> {
            let map = case[key].as_object().unwrap();
            map.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                .collect()
        };

        let propagators = case["propagators"].as_str().unwrap();
        let o = start(&[
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:1"),
            // Nobody listens there, and the last batch must not wait.
            ("OTEL_EXPORTER_OTLP_TIMEOUT", "50"),
            ("OTEL_PROPAGATORS", propagators),
            ("IMGPROXY_OPEN_TELEMETRY_PROPAGATE_EXTERNAL", "true"),
        ])
        .await;
        let input = map("in");
        let headers: Vec<_> = input
            .iter()
            .flat_map(|(k, v)| v.split('\n').map(move |line| (k.as_str(), line)))
            .collect();
        let span = o.start_request(&request(&headers), URI, "");
        let mut out = HeaderMap::new();
        o.inject_headers(&span, &mut out);

        let want = map("out");
        assert_eq!(out.len(), want.len(), "{case} {out:?}");
        for (key, want) in want {
            let key: HeaderName = key.parse().unwrap();
            let got = out[&key].to_str().unwrap();
            if key == "baggage" {
                // Both SDKs keep the baggage in a map without an order.
                let sorted = |list: &str| {
                    let mut members: Vec<_> = list.split(',').map(str::to_owned).collect();
                    members.sort();
                    members
                };
                assert_eq!(sorted(got), sorted(&want), "{case}");
                continue;
            }
            assert!(matches(got, &want), "{case}\n got {got}");
        }
    }
}

/// `<16>` in the pattern stands for as many hexadecimal digits.
fn matches(got: &str, pattern: &str) -> bool {
    let mut rest = got;
    let mut parts = pattern.split('<');
    let Some(tail) = rest.strip_prefix(parts.next().unwrap()) else {
        return false;
    };
    rest = tail;
    for part in parts {
        let (len, literal) = part.split_once('>').unwrap();
        let Some((id, tail)) = rest.split_at_checked(len.parse().unwrap()) else {
            return false;
        };
        let Some(tail) = tail.strip_prefix(literal) else {
            return false;
        };
        if !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        rest = tail;
    }
    rest.is_empty()
}

/// The metadata services of EC2 and ECS. `token` is the head of the response with
/// the token, the other requests must have the token if that head has its TTL.
async fn fake_aws(token: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            let head = String::from_utf8(head).unwrap().to_lowercase();
            let path = head.split(' ').nth(1).unwrap();
            let has_token = head.contains("x-aws-ec2-metadata-token: token\r\n");
            let is_allowed = has_token == token.contains("ttl");
            let mut status = "200 OK";
            let body = match path {
                "/latest/api/token" => {
                    assert!(head.contains("x-aws-ec2-metadata-token-ttl-seconds: 21600\r\n"));
                    status = token;
                    b"token".to_vec()
                }
                "/latest/meta-data/hostname" if is_allowed => b"ip-10-0-0-1.ec2.internal".to_vec(),
                "/latest/dynamic/instance-identity/document" if is_allowed => {
                    fixture("ec2-document.json")
                }
                "/ecs" => fixture("ecs-container.json"),
                "/ecs/task" => fixture("ecs-task.json"),
                path => panic!("unexpected {path}"),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });
    format!("http://{addr}")
}

const TOKEN_WITH_TTL: &str = "200 OK\r\nx-aws-ec2-metadata-token-ttl-seconds: 21600";

/// Go `buildGetTokenOutput` and `tokenProvider.updateToken`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ec2_tokens() {
    for (token, want) in [
        (TOKEN_WITH_TTL, true),
        // Without a TTL it is not a token: the first version of the service.
        ("200 OK", true),
        ("403 Forbidden", true),
        ("400 Bad Request", false),
    ] {
        let collector = Collector::start().await;
        let o = start(&[
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http"),
            (
                "OTEL_EXPORTER_OTLP_ENDPOINT",
                &format!("http://{}", collector.addr),
            ),
            ("AWS_EC2_METADATA_DISABLED", "false"),
            ("AWS_EC2_METADATA_SERVICE_ENDPOINT", &fake_aws(token).await),
        ])
        .await;
        o.finish(&o.start_request(&request(&[]), URI, ""));
        timeout(LIMIT, o.stop()).await.unwrap();

        let traces = traces(&body(collector.requests("/v1/traces")));
        let resource = traces.resource_spans[0].resource.as_ref().unwrap();
        let has_host = resource.attributes.iter().any(|kv| kv.key == "host.id");
        assert_eq!(has_host, want, "{token}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detects_aws() {
    let collector = Collector::start().await;
    let aws = fake_aws(TOKEN_WITH_TTL).await;
    let o = start(&[
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http"),
        (
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            &format!("http://{}", collector.addr),
        ),
        ("AWS_EC2_METADATA_DISABLED", "false"),
        ("AWS_EC2_METADATA_SERVICE_ENDPOINT", &aws),
        ("ECS_CONTAINER_METADATA_URI_V4", &format!("{aws}/ecs")),
        ("HOSTNAME", "host"),
        // The generator got it from its first run: Go keeps the resource.
        ("OTEL_RESOURCE_ATTRIBUTES", "deployment.environment=te%20st"),
    ])
    .await;
    o.finish(&o.start_request(&request(&[]), URI, ""));
    timeout(LIMIT, o.stop()).await.unwrap();

    let resource = |body: &[u8]| {
        let mut req = traces(body);
        let resource_spans = req.resource_spans.remove(0);
        let mut resource = resource_spans.resource.unwrap();
        for kv in &mut resource.attributes {
            if kv.key == "container.name" {
                kv.value = text("X");
            }
        }
        (resource, resource_spans.schema_url)
    };
    assert_same(
        &resource(&body(collector.requests("/v1/traces"))),
        &resource(&fixture("aws.bin")),
    );
}
