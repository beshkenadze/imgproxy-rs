//! Port of the Go `monitoring/datadog` package.
//!
//! Datadog has no official tracer for Rust, so this crate speaks the protocols
//! of the agent itself, as `dd-trace-go` and `datadog-go` do: msgpack to
//! `/v0.4/traces` and DogStatsD over UDP.

mod config;
mod container;
mod log;
mod otel_state;
mod payload;
mod process_tags;
mod propagator;
mod sampler;
mod settings;
mod span;
mod startup_log;
mod statsd;
mod trace;
mod tracer;
mod writer;

use std::sync::{Arc, Mutex};

use http::{HeaderMap, Request};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_monitoring_format::{format_err_type, format_segment_name};
use imgproxy_monitoring_stats::Stats;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use config::Config;
pub use span::Span;
use span::lock;
use tracer::Tracer;

/// How the agent names the language of the tracer.
const LANGUAGE: &str = "rust";

/// Datadog traces and metrics. A clone shares them.
#[derive(Clone)]
pub struct Datadog(Arc<Inner>);

struct Inner {
    tracer: Tracer,
    propagate_ext: bool,
    stop_metrics: CancellationToken,
    metrics: Mutex<Option<JoinHandle<()>>>,
}

impl Datadog {
    /// Returns `None` if Datadog is not enabled. The runtime of the caller must
    /// outlive the result.
    pub async fn new(config: &Config, stats: Arc<Stats>, env: &Env) -> Result<Option<Self>> {
        if !config.enabled() {
            return Ok(None);
        }

        let container = tokio::task::spawn_blocking(container::detect)
            .await
            .map_err(|err| Error::text(err.to_string()))?;
        let tracer = Tracer::new(config, &container, env).await?;

        let stop_metrics = CancellationToken::new();
        let mut metrics = None;
        if config.enable_metrics {
            let client = statsd::Client::new(
                &config.agent_host,
                config.statsd_port,
                &config.service,
                container.statsd_id.as_deref(),
                env,
            );
            match client.await {
                Ok(client) => {
                    let run = client.run(stats, config.metrics_interval, stop_metrics.clone());
                    metrics = Some(tokio::spawn(run));
                }
                Err(err) => tracing::warn!("can't initialize DogStatsD client: {err}"),
            }
        }

        Ok(Some(Self(Arc::new(Inner {
            tracer,
            propagate_ext: config.propagate_ext,
            stop_metrics,
            metrics: Mutex::new(metrics),
        }))))
    }

    /// Sends what is left.
    pub async fn stop(&self) {
        self.0.tracer.stop().await;
        self.0.stop_metrics.cancel();
        let metrics = lock(&self.0.metrics).take();
        if let Some(metrics) = metrics {
            let _ = metrics.await;
        }
    }

    /// `request_uri` is the one of the Go `http.Request`. Returns `None` if the
    /// tracing is off.
    pub fn start_request(&self, req: &Request<()>, request_uri: &str) -> Option<Span> {
        self.0.tracer.start_request(req, request_uri)
    }

    /// Reports the status code of a response. Go does it only for an explicit
    /// `WriteHeader`, not for the 200 that the first `Write` implies.
    pub fn write_header(&self, span: &Span, status_code: u16) {
        span.update(|data| data.set_metric("http.status_code", f64::from(status_code)));
    }

    pub fn set_metadata(&self, span: &Span, key: &str, value: &imgproxy_meta::Value) {
        span.set_metadata(key, value);
    }

    pub fn start_span<'a>(
        &self,
        parent: &Span,
        name: &str,
        meta: impl IntoIterator<Item = (&'a String, &'a imgproxy_meta::Value)>,
    ) -> Span {
        let span = self.0.tracer.start_span(parent, format_segment_name(name));
        for (key, value) in meta {
            span.set_metadata(key, value);
        }
        span
    }

    /// Ends a request or a span.
    pub fn finish(&self, span: &Span) {
        self.0.tracer.finish(span);
    }

    /// Go also reports the stack of the caller as `error.handling_stack`.
    pub fn send_error(&self, span: &Span, err_type: &str, err: &Error) {
        span.update(|data| {
            data.error = true;
            data.set_meta("error.message", err.to_string());
            data.set_meta("error.type", format_err_type(err_type, err));
            data.set_meta("error.stack", err.format_stack());
        });
    }

    /// Adds the headers that correlate requests across services.
    pub fn inject_headers(&self, span: &Span, headers: &mut HeaderMap) {
        if self.0.propagate_ext {
            self.0.tracer.inject(span, headers);
        }
    }
}
