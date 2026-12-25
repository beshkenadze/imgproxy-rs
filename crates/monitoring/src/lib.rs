//! Port of the Go `monitoring` package without its backends (Prometheus, New
//! Relic, DataDog, OpenTelemetry, CloudWatch).
//!
//! The facade keeps the Go API, so that its callers read as in Go, and does
//! what Go does when no backend is enabled. [`imgproxy_meta::Meta`] takes the
//! place of `context.Context`.

mod config;
mod meta;

pub use imgproxy_monitoring_defs as defs;
pub use imgproxy_monitoring_format as format;
pub use imgproxy_monitoring_stats as stats;

use std::sync::Arc;

use http::{HeaderMap, Request};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use tokio_util::sync::CancellationToken;

pub use config::Config;
pub use meta::{META_PREFIX, Meta, meta_key, new_meta_from_context};
pub use stats::Stats;

/// Finishes a request or a span when dropped, like the deferred Go
/// `context.CancelFunc`. Bind it to a named variable: `_` drops it at once.
#[must_use = "the span ends when this value is dropped"]
pub struct SpanGuard(());

pub struct Monitoring {
    stats: Arc<Stats>,
}

impl Monitoring {
    pub fn new(config: &Config, workers_number: i64, env: &Env) -> Result<Self> {
        config.validate(env)?;

        // Go `otel.New` logs its state; an enabled OpenTelemetry does not get
        // past `validate`.
        tracing::info!(
            enabled = false,
            logs = false,
            metrics = false,
            "OpenTelemetry monitoring"
        );

        Ok(Self {
            stats: Arc::new(Stats::new(workers_number)),
        })
    }

    /// Whether at least one backend is enabled.
    pub fn enabled(&self) -> bool {
        false
    }

    pub fn stats(&self) -> &Arc<Stats> {
        &self.stats
    }

    pub async fn stop(&self) {}

    /// Starts the Prometheus metrics server, which cancels `cancel` if it fails.
    pub fn start_prometheus(&self, _cancel: CancellationToken) -> Result<()> {
        Ok(())
    }

    /// Unlike Go, does not wrap the response writer.
    pub fn start_request(
        &self,
        ctx: &imgproxy_meta::Meta,
        _req: &Request<()>,
    ) -> (imgproxy_meta::Meta, SpanGuard) {
        (ctx.clone(), SpanGuard(()))
    }

    /// Starts a span as a child of the current one.
    pub fn start_span(
        &self,
        ctx: &imgproxy_meta::Meta,
        _name: &str,
        _meta: Meta,
    ) -> (imgproxy_meta::Meta, SpanGuard) {
        (ctx.clone(), SpanGuard(()))
    }

    pub fn send_error(&self, _ctx: &imgproxy_meta::Meta, _err_type: &str, _err: &Error) {}

    /// Adds the headers that correlate requests across services.
    pub fn inject_headers(&self, _ctx: &imgproxy_meta::Meta, _headers: &mut HeaderMap) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_backend_is_enabled() {
        let m = Monitoring::new(&Config::default(), 4, &Env::default()).unwrap();
        let ctx = imgproxy_meta::Meta::background().new_context(None);
        ctx.set("key", 1);

        let (span_ctx, _span) = m.start_span(&ctx, "Queue", Meta::new());
        let mut headers = HeaderMap::new();
        m.inject_headers(&span_ctx, &mut headers);

        assert!(!m.enabled());
        assert!(headers.is_empty());
        assert_eq!(span_ctx.get::<i32>("key"), Some(1));
        assert_eq!(m.stats().workers_number, 4);
    }
}
