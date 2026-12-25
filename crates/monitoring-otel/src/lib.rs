//! Port of the Go `monitoring/otel` package on the OpenTelemetry SDK of Rust.

mod aws;
mod config;
mod exporter;
mod log_sink;
mod metrics;
mod propagator;
mod request;
mod resource;
mod runtime;
mod sdk;
mod settings;
mod span;
mod url;

use std::fmt::Display;
use std::sync::Arc;
use std::time::Duration;

use http::{HeaderMap, Request};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_monitoring_format::{format_err_type, format_segment_name};
use imgproxy_monitoring_stats::Stats;
use opentelemetry::metrics::MeterProvider;
use opentelemetry::trace::{
    Span as _, SpanContext, SpanKind, Status, TraceContextExt, Tracer, TracerProvider,
};
use opentelemetry::{Context, KeyValue};
use opentelemetry_aws::trace::XrayIdGenerator;
use opentelemetry_sdk::logs::{BatchLogProcessor, SdkLoggerProvider};
use opentelemetry_sdk::metrics::{Aggregation, Instrument, InstrumentKind, Stream};
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{BatchSpanProcessor, SdkTracer, SdkTracerProvider};

pub use config::{Config, Protocol};
use exporter::Exporters;
pub use log_sink::{LogAttr, LogSink, LogValue};
use metrics::Metrics;
use propagator::Propagator;
use runtime::Exports;
use sdk::AttributeLimits;
pub use span::Span;
use tokio_util::sync::DropGuard;

/// The maximum time to wait for the shutdown of each provider.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Go `errorHandler`.
fn warn(message: impl Display) {
    tracing::warn!(source = "opentelemetry", "{message}");
}

/// OpenTelemetry traces, metrics and logs. A clone shares them.
#[derive(Clone)]
pub struct Otel(Arc<Inner>);

struct Inner {
    tracer_provider: SdkTracerProvider,
    tracer: SdkTracer,
    limits: AttributeLimits,
    propagator: Option<Propagator>,
    propagate_ext: bool,
    meter_provider: Option<SdkMeterProvider>,
    metrics: Option<Metrics>,
    logger_provider: Option<SdkLoggerProvider>,
    log_sink: Option<LogSink>,
    exports: Exports,
    /// The last field: dropping a provider sends what is left.
    _stop_exports: Arc<DropGuard>,
}

impl Otel {
    /// Returns `None` if OpenTelemetry is not enabled. The runtime of the
    /// caller must outlive the result: the errors of exports are logged there.
    ///
    /// `log_level` is the Go `slog` level of the logger.
    pub async fn new(
        config: &Config,
        stats: Arc<Stats>,
        log_level: i64,
        env: &Env,
    ) -> Result<Option<Self>> {
        tracing::info!(
            enabled = config.enable,
            logs = config.enable_logs,
            metrics = config.enable_metrics,
            "OpenTelemetry monitoring"
        );

        if !config.enabled() {
            return Ok(None);
        }

        config.validate()?;

        let (exports, stop_exports) = Exports::start()?;
        let stop_exports = Arc::new(stop_exports);
        let exporters = Exporters::new(config, sdk::temporality(env), &exports, env)?;
        let resource = resource::new(env).await;

        let (span_limits, limits) = sdk::span_limits(env);
        let mut tracer_provider = SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_sampler(sdk::sampler(env))
            .with_span_limits(span_limits)
            .with_span_processor(
                BatchSpanProcessor::builder(exporters.traces)
                    .with_batch_config(sdk::span_batch_config(env))
                    .build(),
            );
        match config.trace_id_generator.as_str() {
            "xray" => {
                tracer_provider = tracer_provider.with_id_generator(XrayIdGenerator::default());
            }
            "random" => {}
            name => {
                return Err(Error::text(format!("unknown Trace ID generator: {name}")));
            }
        }
        let tracer_provider = tracer_provider.build();

        let propagator = if config.propagators.is_empty() {
            None
        } else {
            Some(Propagator::new(&config.propagators)?)
        };

        let logger_provider = exporters.logs.map(|exporter| {
            SdkLoggerProvider::builder()
                .with_resource(resource.clone())
                .with_log_processor(
                    BatchLogProcessor::builder(exporter)
                        .with_batch_config(sdk::log_batch_config(env))
                        .build(),
                )
                .build()
        });
        let log_sink = logger_provider.clone().map(|provider| {
            LogSink::new(
                provider,
                config.logger_name.clone(),
                config.log_level.unwrap_or(log_level),
                sdk::log_limits(env),
                Arc::clone(&stop_exports),
            )
        });

        let meter_provider = exporters.metrics.map(|exporter| {
            let mut builder = SdkMeterProvider::builder()
                .with_resource(resource)
                .with_reader(
                    PeriodicReader::builder(exporter)
                        .with_interval(config.metrics_interval)
                        .build(),
                );
            if sdk::exponential_histograms(env) {
                builder = builder.with_view(exponential_histogram);
            }
            builder.build()
        });
        let metrics = meter_provider
            .as_ref()
            .map(|provider| Metrics::new(&provider.meter("imgproxy"), stats));

        Ok(Some(Self(Arc::new(Inner {
            tracer: tracer_provider.tracer("imgproxy"),
            tracer_provider,
            limits,
            propagator,
            propagate_ext: config.propagate_ext,
            meter_provider,
            metrics,
            logger_provider,
            log_sink,
            exports,
            _stop_exports: stop_exports,
        }))))
    }

    /// Sends what is left. Each of the providers gets up to 5 seconds, then the
    /// exports that still run are cancelled.
    pub async fn stop(&self) {
        let this = self.clone();
        // The SDK blocks the thread.
        let stopped = tokio::task::spawn_blocking(move || {
            let _ = this.0.tracer_provider.shutdown_with_timeout(STOP_TIMEOUT);
            if let Some(provider) = &this.0.meter_provider {
                let _ = provider.shutdown_with_timeout(STOP_TIMEOUT);
            }
            if let Some(provider) = &this.0.logger_provider {
                let _ = provider.shutdown_with_timeout(STOP_TIMEOUT);
            }
            this.0.exports.stop();
        });
        let _ = stopped.await;
    }

    /// `request_uri` and `remote_addr` are the ones of the Go `http.Request`.
    pub fn start_request(&self, req: &Request<()>, request_uri: &str, remote_addr: &str) -> Span {
        let parent = match &self.0.propagator {
            Some(propagator) => propagator.extract(req.headers()),
            None => Context::new(),
        };

        let span = self.start("/request".to_owned(), SpanKind::Server, &parent, None);
        for KeyValue { key, value, .. } in request::attributes(req, remote_addr) {
            span.set_attribute(key, value);
        }
        span.set_attribute("http.url", request_uri.to_owned());

        if let Some(metrics) = &self.0.metrics {
            metrics.request();
        }
        span
    }

    /// Reports the status code of a response. Go does it only for an explicit
    /// `WriteHeader`, not for the 200 that the first `Write` implies.
    pub fn write_header(&self, span: &Span, status_code: u16) {
        span.set_status(request::status(status_code));
        span.set_attribute("http.status_code", i64::from(status_code));
        if let Some(metrics) = &self.0.metrics {
            metrics.status_code(status_code);
        }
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
        let name = format_segment_name(name);
        let span = self.start(
            name.clone(),
            SpanKind::Internal,
            parent.context(),
            Some(name),
        );
        for (key, value) in meta {
            span.set_metadata(key, value);
        }
        span
    }

    fn start(
        &self,
        name: String,
        kind: SpanKind,
        parent: &Context,
        own_name: Option<String>,
    ) -> Span {
        let tracer = &self.0.tracer;
        let builder = tracer.span_builder(name).with_kind(kind);
        let span = tracer.build_with_context(builder, parent);

        // The SDK clears all the flags of a span that is not sampled.
        let sc = span.span_context();
        let flags = parent
            .span()
            .span_context()
            .trace_flags()
            .with_sampled(false);
        let cx = if !sc.is_sampled() && sc.trace_flags() != flags {
            let state = sc.trace_state().clone();
            let sc = SpanContext::new(sc.trace_id(), sc.span_id(), flags, false, state);
            parent.with_remote_span_context(sc)
        } else {
            parent.with_span(span)
        };
        Span::new(cx, own_name, self.0.limits)
    }

    /// Ends a request or a span.
    pub fn finish(&self, span: &Span) {
        span.end();
        if let Some(metrics) = &self.0.metrics {
            match span.name() {
                None => metrics.request_duration(span.seconds()),
                Some(name) => metrics.span_duration(name, span.seconds()),
            }
        }
    }

    /// `span` is `None` for an error outside of a request.
    pub fn send_error(&self, span: Option<&Span>, err_type: &str, err: &Error) {
        if let Some(span) = span {
            span.set_status(Status::error(err.to_string()));
            span.context().span().add_event(
                "exception",
                vec![
                    KeyValue::new("exception.type", format_err_type(err_type, err)),
                    KeyValue::new("exception.message", err.to_string()),
                    KeyValue::new("exception.stacktrace", err.format_stack()),
                ],
            );
        }
        if let Some(metrics) = &self.0.metrics {
            metrics.error(err_type);
        }
    }

    /// Adds the headers that correlate requests across services.
    pub fn inject_headers(&self, span: &Span, headers: &mut HeaderMap) {
        if self.0.propagate_ext
            && let Some(propagator) = &self.0.propagator
        {
            propagator.inject(span.context(), headers);
        }
    }

    /// Where to send the logs, if their export is on.
    pub fn log_sink(&self) -> Option<LogSink> {
        self.0.log_sink.clone()
    }
}

fn exponential_histogram(instrument: &Instrument) -> Option<Stream> {
    if instrument.kind() != InstrumentKind::Histogram {
        return None;
    }
    Stream::builder()
        .with_aggregation(Aggregation::Base2ExponentialHistogram {
            max_size: 160,
            max_scale: 20,
            record_min_max: true,
        })
        .build()
        .ok()
}
