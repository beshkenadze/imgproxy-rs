//! Port of the Go `monitoring` package. New Relic is not ported.
//!
//! [`imgproxy_meta::Meta`] takes the place of `context.Context`: it carries the
//! current spans.

mod config;
mod log_hook;
mod meta;

pub use imgproxy_monitoring_defs as defs;
pub use imgproxy_monitoring_format as format;
pub use imgproxy_monitoring_stats as stats;

use std::sync::Arc;

use http::{HeaderMap, Request};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_monitoring_cloudwatch::CloudWatch;
use imgproxy_monitoring_datadog::{self as datadog, Datadog};
use imgproxy_monitoring_otel::{self as otel, Otel};
use imgproxy_monitoring_prometheus::{Prometheus, Timer};
use imgproxy_responsewriter::Writer;
use tokio_util::sync::CancellationToken;

pub use config::Config;
pub use imgproxy_monitoring_prometheus::IMGPROXY_PROMETHEUS_BIND;
use log_hook::{LogHook, slog_level};
pub use meta::{META_PREFIX, Meta, meta_key, new_meta_from_context};
pub use stats::Stats;

pub struct Monitoring {
    stats: Arc<Stats>,
    /// `None` if no backend is enabled.
    backends: Option<Arc<Backends>>,
}

struct Backends {
    prometheus: Option<Prometheus>,
    datadog: Option<Datadog>,
    otel: Option<Otel>,
    cloudwatch: Option<CloudWatch>,
}

/// The current spans, which [`imgproxy_meta::Meta`] carries.
struct Spans {
    datadog: Option<datadog::Span>,
    otel: Option<otel::Span>,
}

/// Finishes a request or a span when dropped, like the deferred Go
/// `context.CancelFunc`. Bind it to a named variable: `_` drops it at once.
#[must_use = "the span ends when this value is dropped"]
pub struct SpanGuard {
    _ending: Option<Box<Ending>>,
}

struct Ending {
    backends: Arc<Backends>,
    spans: Option<Arc<Spans>>,
    timer: Option<Timer>,
    /// The metadata of a request, which its spans get at the end.
    request: Option<imgproxy_meta::Meta>,
}

impl SpanGuard {
    fn new(ending: Ending) -> Self {
        Self {
            _ending: Some(Box::new(ending)),
        }
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        if let (Some(ctx), Some(spans)) = (&self.request, &self.spans) {
            for (key, value) in &new_meta_from_context(ctx, &[]) {
                if let Some((datadog, span)) = self.backends.datadog(spans) {
                    datadog.set_metadata(span, key, value);
                }
                if let Some((otel, span)) = self.backends.otel(spans) {
                    otel.set_metadata(span, key, value);
                }
            }
        }

        drop(self.timer.take());
        if let Some(spans) = &self.spans {
            if let Some((datadog, span)) = self.backends.datadog(spans) {
                datadog.finish(span);
            }
            if let Some((otel, span)) = self.backends.otel(spans) {
                otel.finish(span);
            }
        }
    }
}

impl Backends {
    fn datadog<'a>(&'a self, spans: &'a Spans) -> Option<(&'a Datadog, &'a datadog::Span)> {
        self.datadog.as_ref().zip(spans.datadog.as_ref())
    }

    fn otel<'a>(&'a self, spans: &'a Spans) -> Option<(&'a Otel, &'a otel::Span)> {
        self.otel.as_ref().zip(spans.otel.as_ref())
    }

    fn write_header(&self, spans: &Spans, status_code: u16) {
        if let Some(prometheus) = &self.prometheus {
            prometheus.write_header(status_code);
        }
        if let Some((datadog, span)) = self.datadog(spans) {
            datadog.write_header(span, status_code);
        }
        if let Some((otel, span)) = self.otel(spans) {
            otel.write_header(span, status_code);
        }
    }
}

impl Monitoring {
    /// The logger must be running if OpenTelemetry exports the logs. The end of
    /// `ctx` stops CloudWatch; the other backends run until [`Monitoring::stop`].
    pub async fn new(
        ctx: &CancellationToken,
        config: &Config,
        workers_number: i64,
        env: &Env,
    ) -> Result<Self> {
        config.validate()?;

        let stats = Arc::new(Stats::new(workers_number));
        let stats_for_backend = || Arc::clone(&stats);

        let prometheus = Prometheus::new(&config.prometheus, stats_for_backend())?;
        let datadog = Datadog::new(&config.datadog, stats_for_backend(), env).await?;
        let log_level = slog_level(imgproxy_logger::level());
        let otel = Otel::new(&config.otel, stats_for_backend(), log_level, env).await?;
        // Before anything else can fail: the hook also exports that error.
        if let Some(sink) = otel.as_ref().and_then(Otel::log_sink) {
            imgproxy_logger::add_hook(Arc::new(LogHook(sink)));
        }
        let cloudwatch = CloudWatch::new(ctx, &config.cloudwatch, stats_for_backend(), env).await?;

        let enabled =
            prometheus.is_some() || datadog.is_some() || otel.is_some() || cloudwatch.is_some();
        let backends = enabled.then(|| {
            Arc::new(Backends {
                prometheus,
                datadog,
                otel,
                cloudwatch,
            })
        });
        Ok(Self { stats, backends })
    }

    /// What [`Monitoring::new`] returns for the default config.
    pub fn without_backends(workers_number: i64) -> Self {
        Self {
            stats: Arc::new(Stats::new(workers_number)),
            backends: None,
        }
    }

    /// Whether at least one backend is enabled.
    pub fn enabled(&self) -> bool {
        self.backends.is_some()
    }

    pub fn stats(&self) -> &Arc<Stats> {
        &self.stats
    }

    /// Sends what is left. The Prometheus server stops with its token.
    pub async fn stop(&self) {
        let Some(backends) = &self.backends else {
            return;
        };
        if let Some(datadog) = &backends.datadog {
            datadog.stop().await;
        }
        if let Some(otel) = &backends.otel {
            otel.stop().await;
        }
        if let Some(cloudwatch) = &backends.cloudwatch {
            cloudwatch.stop().await;
        }
    }

    /// Starts the Prometheus metrics server, which cancels `cancel` if it fails.
    pub fn start_prometheus(&self, cancel: CancellationToken) -> Result<()> {
        match self.backends.as_ref().and_then(|b| b.prometheus.as_ref()) {
            Some(prometheus) => prometheus.start_server(cancel),
            None => Ok(()),
        }
    }

    /// Unlike Go, does not wrap the response writer: it gets an observer.
    /// `request_uri` and `remote_addr` are the ones of the Go `http.Request`.
    pub fn start_request(
        &self,
        ctx: &imgproxy_meta::Meta,
        rw: &mut Writer,
        req: &Request<()>,
        request_uri: &str,
        remote_addr: &str,
    ) -> (imgproxy_meta::Meta, SpanGuard) {
        let Some(backends) = &self.backends else {
            return (ctx.clone(), SpanGuard { _ending: None });
        };

        let timer = backends.prometheus.as_ref().map(Prometheus::start_request);
        let spans = Arc::new(Spans {
            datadog: backends
                .datadog
                .as_ref()
                .and_then(|datadog| datadog.start_request(req, request_uri)),
            otel: backends
                .otel
                .as_ref()
                .map(|otel| otel.start_request(req, request_uri, remote_addr)),
        });

        let observed = (Arc::clone(backends), Arc::clone(&spans));
        rw.set_observer(move |status_code| observed.0.write_header(&observed.1, status_code));

        let ctx = ctx.with_span(spans.clone());
        let ending = Ending {
            backends: Arc::clone(backends),
            spans: Some(spans),
            timer,
            request: Some(ctx.clone()),
        };
        (ctx, SpanGuard::new(ending))
    }

    /// Starts a span as a child of the current one.
    pub fn start_span(
        &self,
        ctx: &imgproxy_meta::Meta,
        name: &str,
        meta: Meta,
    ) -> (imgproxy_meta::Meta, SpanGuard) {
        let Some(backends) = &self.backends else {
            return (ctx.clone(), SpanGuard { _ending: None });
        };

        let timer = backends.prometheus.as_ref().map(|p| p.start_span(name));
        // As in Go, there are no spans outside of a request.
        let spans = ctx.span::<Spans>().map(|parent| {
            Arc::new(Spans {
                datadog: backends
                    .datadog(parent)
                    .map(|(datadog, span)| datadog.start_span(span, name, &meta)),
                otel: backends
                    .otel(parent)
                    .map(|(otel, span)| otel.start_span(span, name, &meta)),
            })
        });

        let ctx = match &spans {
            Some(spans) => ctx.with_span(spans.clone()),
            None => ctx.clone(),
        };
        let ending = Ending {
            backends: Arc::clone(backends),
            spans,
            timer,
            request: None,
        };
        (ctx, SpanGuard::new(ending))
    }

    pub fn send_error(&self, ctx: &imgproxy_meta::Meta, err_type: &str, err: &Error) {
        let Some(backends) = &self.backends else {
            return;
        };
        let spans = ctx.span::<Spans>();

        if let Some(prometheus) = &backends.prometheus {
            prometheus.send_error(err_type);
        }
        if let Some((datadog, span)) = spans.and_then(|spans| backends.datadog(spans)) {
            datadog.send_error(span, err_type, err);
        }
        if let Some(otel) = &backends.otel {
            otel.send_error(spans.and_then(|spans| spans.otel.as_ref()), err_type, err);
        }
    }

    /// Adds the headers that correlate requests across services.
    pub fn inject_headers(&self, ctx: &imgproxy_meta::Meta, headers: &mut HeaderMap) {
        let Some(backends) = &self.backends else {
            return;
        };
        let Some(spans) = ctx.span::<Spans>() else {
            return;
        };

        if let Some((datadog, span)) = backends.datadog(spans) {
            datadog.inject_headers(span, headers);
        }
        if let Some((otel, span)) = backends.otel(spans) {
            otel.inject_headers(span, headers);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU16, Ordering};

    use http::Method;
    use imgproxy_errorreport_common::testing::{FakeServer, Response};
    use imgproxy_responsewriter::{Factory, WriteDeadline, new_response};
    use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
    use prost::Message;

    use super::*;

    #[tokio::test]
    async fn no_backend_is_enabled() {
        let config = Config::load_from_env(&Env::default()).unwrap();
        for m in [
            Monitoring::new(&CancellationToken::new(), &config, 4, &Env::default())
                .await
                .unwrap(),
            Monitoring::without_backends(4),
        ] {
            let ctx = imgproxy_meta::Meta::background().new_context(None);
            ctx.set("key", 1);

            let (span_ctx, span) = m.start_span(&ctx, "Queue", Meta::new());
            let mut headers = HeaderMap::new();
            m.inject_headers(&span_ctx, &mut headers);

            assert!(!m.enabled());
            assert!(headers.is_empty());
            assert!(span._ending.is_none() && span_ctx.span::<Spans>().is_none());
            assert_eq!(span_ctx.get::<i32>("key"), Some(1));
            assert_eq!(m.stats().workers_number, 4);
            m.stop().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn spans_reach_blocking_threads() {
        let collector = FakeServer::start(|_| Response::new(200, ""));
        let env = Env::from_pairs([
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "true"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", &collector.url),
            // One batch, which `stop` sends.
            ("OTEL_BSP_SCHEDULE_DELAY", "60000"),
            ("AWS_EC2_METADATA_DISABLED", "true"),
        ]);
        let config = Config::load_from_env(&env).unwrap();
        let ctx = CancellationToken::new();
        let m = Monitoring::new(&ctx, &config, 1, &env).await.unwrap();
        let m = Arc::new(m);
        let (http, _response) = new_response(
            &Method::GET,
            WriteDeadline::default(),
            CancellationToken::new(),
        );
        let factory = Factory::new(&Default::default(), &Env::default()).unwrap();
        let mut rw = factory.new_writer(http);

        let ctx = imgproxy_meta::Meta::background().new_context(None);
        let (ctx, request) = m.start_request(&ctx, &mut rw, &Request::new(()), "/", "");
        let monitoring = Arc::clone(&m);
        tokio::task::spawn_blocking(move || {
            let (ctx, _outer) = monitoring.start_span(&ctx, "Outer", Meta::new());
            let _inner = monitoring.start_span(&ctx, "Inner", Meta::new());
        })
        .await
        .unwrap();
        drop(request);
        m.stop().await;

        let export = ExportTraceServiceRequest::decode(&*collector.next().body).unwrap();
        let spans = &export.resource_spans[0].scope_spans[0].spans;
        assert_eq!(spans.len(), 3);
        let span = |name: &str| spans.iter().find(|span| span.name == name).unwrap();
        for (child, parent) in [("outer", "/request"), ("inner", "outer")] {
            let (child, parent) = (span(child), span(parent));
            assert_eq!(child.parent_span_id, parent.span_id);
            assert_eq!(child.trace_id, parent.trace_id);
        }
    }

    #[test]
    fn request_without_backends_has_no_span_and_no_observer() {
        let (http, _response) = new_response(
            &Method::GET,
            WriteDeadline::default(),
            CancellationToken::new(),
        );
        let factory = Factory::new(&Default::default(), &Env::default()).unwrap();
        let mut rw = factory.new_writer(http);
        let seen = Arc::new(AtomicU16::new(0));
        let observer = Arc::clone(&seen);
        rw.set_observer(move |status| observer.store(status, Ordering::Relaxed));

        let m = Monitoring::without_backends(1);
        let ctx = imgproxy_meta::Meta::background().new_context(None);
        let (ctx, span) = m.start_request(&ctx, &mut rw, &Request::new(()), "/", "");
        assert!(span._ending.is_none() && ctx.span::<Spans>().is_none());

        // The observer from before is still there.
        rw.write_header(204);
        assert_eq!(seen.load(Ordering::Relaxed), 204);
    }
}
