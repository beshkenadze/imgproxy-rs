use std::collections::HashMap;
use std::error::Error;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderName, HeaderValue};
use imgproxy_env::Env;
use reqwest::{NoProxy, Proxy};
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::container::Container;
use crate::log::ErrorLog;
use crate::payload::Payload;
use crate::sampler::Sampler;
use crate::settings::{Settings, get};
use crate::span::{SpanData, lock};
use crate::trace::Chunk;

/// The maximum number of trace chunks that wait for the writer.
const QUEUE_SIZE: usize = 1000;
/// The agent takes twice as much.
const PAYLOAD_SIZE_LIMIT: usize = 9_961_472 / 2;
const FLUSH_INTERVAL: Duration = Duration::from_secs(2);
const MAX_CONCURRENT_REQUESTS: usize = 100;

/// Sends the trace chunks to the agent.
pub(crate) struct Writer {
    queue: mpsc::Sender<Chunk>,
    dropped: Arc<AtomicU32>,
    stop: CancellationToken,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Writer {
    pub(crate) fn new(transport: Transport, sampler: Arc<Sampler>, settings: &Settings) -> Self {
        let (queue, chunks) = mpsc::channel(QUEUE_SIZE);
        let dropped = Arc::new(AtomicU32::new(0));
        let stop = CancellationToken::new();
        let worker = Worker {
            sender: Arc::new(Sender {
                transport,
                sampler,
                retries: settings.retries,
                retry_interval: settings.retry_interval,
                errors: Mutex::new(ErrorLog::new(settings.logging_rate)),
            }),
            payload: Payload::default(),
            slots: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            requests: JoinSet::new(),
            dropped: dropped.clone(),
        };
        let task = tokio::spawn(worker.run(chunks, stop.clone()));
        Self {
            queue,
            dropped,
            stop,
            task: Mutex::new(Some(task)),
        }
    }

    pub(crate) fn push(&self, chunk: Chunk) {
        if self.queue.try_send(chunk).is_err() && !self.stop.is_cancelled() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Sends what is left.
    pub(crate) async fn stop(&self) {
        self.stop.cancel();
        let task = lock(&self.task).take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}

struct Worker {
    sender: Arc<Sender>,
    payload: Payload,
    slots: Arc<Semaphore>,
    requests: JoinSet<()>,
    dropped: Arc<AtomicU32>,
}

impl Worker {
    async fn run(mut self, mut chunks: mpsc::Receiver<Chunk>, stop: CancellationToken) {
        let mut tick = tokio::time::interval(FLUSH_INTERVAL);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                chunk = chunks.recv() => match chunk {
                    Some(chunk) => self.add(&chunk).await,
                    None => break,
                },
                _ = tick.tick() => {
                    self.flush().await;
                    self.report_errors();
                }
                () = stop.cancelled() => break,
            }
        }

        chunks.close();
        while let Some(chunk) = chunks.recv().await {
            self.add(&chunk).await;
        }
        self.flush().await;
        while self.requests.join_next().await.is_some() {}
        self.report_errors();
        lock(&self.sender.errors).flush();
    }

    async fn add(&mut self, chunk: &[Option<SpanData>]) {
        self.payload.push(chunk);
        if self.payload.size() > PAYLOAD_SIZE_LIMIT {
            self.flush().await;
        }
    }

    async fn flush(&mut self) {
        while self.requests.try_join_next().is_some() {}
        if self.payload.traces == 0 {
            return;
        }
        let payload = std::mem::take(&mut self.payload);
        let Ok(slot) = self.slots.clone().acquire_owned().await else {
            return;
        };
        let sender = self.sender.clone();
        self.requests.spawn(async move {
            sender.send(payload).await;
            drop(slot);
        });
    }

    fn report_errors(&self) {
        let mut errors = lock(&self.sender.errors);
        let dropped = self.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            errors.error(
                "queue",
                format_args!("{dropped} traces dropped through payload queue"),
            );
        }
        errors.flush_due();
    }
}

struct Sender {
    transport: Transport,
    sampler: Arc<Sampler>,
    retries: u32,
    retry_interval: Duration,
    errors: Mutex<ErrorLog>,
}

impl Sender {
    async fn send(&self, payload: Payload) {
        let traces = payload.traces;
        let body = bytes::Bytes::from(payload.into_body());

        let mut error = String::new();
        for attempt in 1..=u64::from(self.retries) + 1 {
            match self.transport.send(traces, body.clone()).await {
                Ok(answer) => {
                    if let Some(rates) = parse_rates(&answer) {
                        self.sampler.update(rates);
                    }
                    return;
                }
                Err(err) => error = err,
            }
            if attempt % 5 == 0 {
                lock(&self.errors).error(
                    "attempt",
                    format_args!(
                        "failure sending traces (attempt {attempt} of {}): {error}",
                        u64::from(self.retries) + 1
                    ),
                );
            }
            tokio::time::sleep(self.retry_interval).await;
        }
        lock(&self.errors).error("lost", format_args!("lost {traces} traces: {error}"));
    }
}

/// `None` if Go cannot decode the answer, then the rates stay as they are.
fn parse_rates(answer: &[u8]) -> Option<HashMap<String, f64>> {
    let answer = serde_json::Deserializer::from_slice(answer)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    if !answer.is_object() && !answer.is_null() {
        return None;
    }
    match &answer["rate_by_service"] {
        Value::Null => Some(HashMap::new()),
        Value::Object(rates) => rates
            .iter()
            .map(|(key, rate)| {
                let rate = if rate.is_null() { 0.0 } else { rate.as_f64()? };
                Some((key.clone(), rate))
            })
            .collect(),
        _ => None,
    }
}

/// The agent.
pub(crate) struct Transport {
    client: reqwest::Client,
    pub(crate) url: String,
    headers: HeaderMap,
}

impl Transport {
    pub(crate) fn new(
        host: &str,
        port: i64,
        container: &Container,
        settings: &Settings,
        env: &Env,
    ) -> reqwest::Result<Self> {
        let mut client = reqwest::Client::builder()
            .no_proxy()
            .pool_idle_timeout(Duration::from_secs(90));
        if let Some(timeout) = settings.timeout {
            client = client.timeout(timeout);
        }
        if let Some(proxy) = proxy(host, env)? {
            client = client.proxy(proxy);
        }

        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/msgpack"),
        );
        for (name, value) in [
            ("datadog-meta-lang", Some(crate::LANGUAGE)),
            ("datadog-meta-tracer-version", Some(imgproxy_base::VERSION)),
            ("datadog-client-computed-top-level", Some("t")),
            ("datadog-client-dropped-p0-traces", Some("0")),
            ("datadog-client-dropped-p0-spans", Some("0")),
            ("datadog-container-id", container.id.as_deref()),
            ("datadog-entity-id", container.entity_id.as_deref()),
            ("datadog-external-env", get(env, "DD_EXTERNAL_ENV")),
        ] {
            if let Some(value) = value.and_then(|v| HeaderValue::from_str(v).ok()) {
                headers.insert(HeaderName::from_static(name), value);
            }
        }

        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        Ok(Self {
            client: client.build()?,
            url: format!("http://{host}:{port}/v0.4/traces"),
            headers,
        })
    }

    /// Returns the body of the answer.
    async fn send(&self, traces: usize, body: bytes::Bytes) -> Result<Vec<u8>, String> {
        let request = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .header("x-datadog-trace-count", traces)
            .header("idempotency-key", format!("{:032x}", fastrand::u128(..)))
            .body(body);
        let mut response = request.send().await.map_err(|err| describe(&err))?;

        let status = response.status();
        if status.is_client_error() || status.is_server_error() {
            let reason = status.canonical_reason().unwrap_or_default();
            let text = response.chunk().await.ok().flatten().unwrap_or_default();
            if text.is_empty() {
                return Err(reason.to_owned());
            }
            let text = String::from_utf8_lossy(&text[..text.len().min(1000)]);
            return Err(format!("{text} (Status: {reason})"));
        }
        // An answer that breaks off is not an error: the agent has the traces.
        let answer = response.bytes().await.unwrap_or_default();
        Ok(answer.into())
    }

    /// Sends no traces to know whether the agent answers.
    pub(crate) async fn check(&self) -> Result<(), String> {
        let empty = Payload::default().into_body();
        let request = self.client.post(&self.url).headers(self.headers.clone());
        let request = request.header("x-datadog-trace-count", 0).body(empty);
        request.send().await.map_err(|err| describe(&err))?;
        Ok(())
    }
}

fn describe(err: &dyn Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(err) = source {
        text.push_str(": ");
        text.push_str(&err.to_string());
        source = err.source();
    }
    text
}

/// Go `http.ProxyFromEnvironment`, which does not use a proxy for the local
/// host.
fn proxy(host: &str, env: &Env) -> reqwest::Result<Option<Proxy>> {
    let is_local = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if is_local {
        return Ok(None);
    }
    let get_any = |upper, lower| get(env, upper).or_else(|| get(env, lower));
    get_any("HTTP_PROXY", "http_proxy")
        .map(|url| {
            let exceptions = get_any("NO_PROXY", "no_proxy").and_then(NoProxy::from_string);
            Ok(Proxy::http(url)?.no_proxy(exceptions))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rates() {
        let rates = parse_rates(br#"{"rate_by_service":{"service:,env:":0.5}} rest"#);
        assert_eq!(rates.unwrap()["service:,env:"], 0.5);
        assert!(parse_rates(b"{}").unwrap().is_empty());
        assert!(parse_rates(b"OK\n").is_none());
        assert!(parse_rates(b"").is_none());

        for empty in [r#"{"rate_by_service":null}"#, "null"] {
            assert!(parse_rates(empty.as_bytes()).unwrap().is_empty());
        }
        let rates = parse_rates(br#"{"rate_by_service":{"a":null}}"#);
        assert_eq!(rates.unwrap()["a"], 0.0);
        // One bad rate makes the whole answer useless.
        for bad in [
            r#"{"rate_by_service":{"a":0.5,"b":"1"}}"#,
            r#"{"rate_by_service":[]}"#,
            "[]",
        ] {
            assert!(parse_rates(bad.as_bytes()).is_none(), "{bad}");
        }
    }

    #[test]
    fn chooses_proxy() {
        let env = Env::from_pairs([("HTTP_PROXY", "http://proxy:3128")]);
        assert!(proxy("agent", &env).unwrap().is_some());
        for local in ["localhost", "127.0.0.1", "::1"] {
            assert!(proxy(local, &env).unwrap().is_none());
        }
        assert!(proxy("agent", &Env::default()).unwrap().is_none());
    }
}
