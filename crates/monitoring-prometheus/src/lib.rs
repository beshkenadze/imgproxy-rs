//! Port of the Go `monitoring/prometheus` package.
//!
//! The metrics server also gives what the default registry of the Go client
//! library has: the metrics of the process (on Linux only) and of the scrapes.
//! Not ported: the metrics of the Go runtime (`go_*`) and the protobuf format.

mod config;
mod metrics;
mod process;
mod server;
mod text;

use std::sync::Arc;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_monitoring_defs as defs;
use imgproxy_monitoring_format::format_segment_name;
use imgproxy_monitoring_stats::Stats;
use imgproxy_vips::stats as vips_stats;
use tokio_util::sync::CancellationToken;

pub use config::{Config, IMGPROXY_PROMETHEUS_BIND};
pub use metrics::Timer;
use metrics::{Counter, CounterVec, Family, Gauge, Histogram, HistogramVec, Kind, Sample};

/// The Prometheus metrics. A clone shares them.
#[derive(Clone)]
pub struct Prometheus {
    metrics: Arc<Metrics>,
}

struct Metrics {
    config: Config,
    stats: Arc<Stats>,

    requests_total: Counter,
    status_codes_total: CounterVec,
    errors_total: CounterVec,

    request_duration: Arc<Histogram>,
    request_span_duration: HistogramVec,

    scrapes_total: CounterVec,
    scrapes_in_flight: Gauge,
}

impl Prometheus {
    /// Returns `None` if Prometheus is not enabled.
    pub fn new(config: &Config, stats: Arc<Stats>) -> Result<Option<Self>> {
        if !config.enabled() {
            return Ok(None);
        }

        config.validate()?;

        let scrapes_total = CounterVec::new("code");
        for code in ["200", "500", "503"] {
            scrapes_total.add(code, 0);
        }

        Ok(Some(Self {
            metrics: Arc::new(Metrics {
                config: config.clone(),
                stats,
                requests_total: Counter::default(),
                status_codes_total: CounterVec::new("status"),
                errors_total: CounterVec::new("type"),
                request_duration: Arc::default(),
                request_span_duration: HistogramVec::new("span"),
                scrapes_total,
                scrapes_in_flight: Gauge::default(),
            }),
        }))
    }

    /// Starts the metrics server in the background. Must be called in a `tokio`
    /// runtime. `cancel` is cancelled when the server stops.
    pub fn start_server(&self, cancel: CancellationToken) -> Result<()> {
        let bind = &self.metrics.config.bind;
        let listener = server::listen(bind).map_err(|err| {
            Error::text(format!("listen tcp {bind}: {err}"))
                .with_prefix("can't start Prometheus metrics server")
        })?;

        let metrics = Arc::clone(&self.metrics);
        tokio::spawn(async move {
            tracing::info!("Starting Prometheus server at {}", metrics.config.bind);
            let err = server::serve(listener, metrics).await;
            tracing::error!("{err}");
            cancel.cancel();
        });

        Ok(())
    }

    /// Counts the request and times it until the result is dropped.
    pub fn start_request(&self) -> Timer {
        self.metrics.requests_total.inc();
        Timer::new(Arc::clone(&self.metrics.request_duration))
    }

    /// Counts the status code of a response. Go counts only an explicit
    /// `WriteHeader`, not the 200 that the first `Write` implies.
    pub fn write_header(&self, status_code: u16) {
        self.metrics
            .status_codes_total
            .add(&status_code.to_string(), 1);
    }

    pub fn start_span(&self, name: &str) -> Timer {
        Timer::new(
            self.metrics
                .request_span_duration
                .with(format_segment_name(name)),
        )
    }

    pub fn send_error(&self, err_type: &str) {
        self.metrics.errors_total.add(err_type, 1);
    }
}

impl Metrics {
    /// The families in the order of their names. As in Go, a metric with labels
    /// is left out until it has a series.
    fn gather(&self) -> Vec<Family> {
        let namespaced = |name: &str, help, kind, samples| Family {
            name: if self.config.namespace.is_empty() {
                name.to_owned()
            } else {
                format!("{}_{name}", self.config.namespace)
            },
            help,
            kind,
            samples,
        };
        let gauge = |name, help, value| namespaced(name, help, Kind::Gauge, Sample::value(value));
        let counter = |name, help, samples| namespaced(name, help, Kind::Counter, samples);
        let histogram = |name, help, samples| namespaced(name, help, Kind::Histogram, samples);

        let mut families = vec![
            counter(
                defs::REQUESTS_TOTAL,
                defs::REQUESTS_TOTAL_DESC,
                self.requests_total.samples(),
            ),
            counter(
                defs::STATUS_CODES_TOTAL,
                defs::STATUS_CODES_TOTAL_DESC,
                self.status_codes_total.samples(),
            ),
            counter(
                defs::ERRORS_TOTAL,
                defs::ERRORS_TOTAL_DESC,
                self.errors_total.samples(),
            ),
            histogram(
                defs::REQUEST_DURATION_SECONDS,
                defs::REQUEST_DURATION_SECONDS_DESC,
                self.request_duration.samples(None),
            ),
            histogram(
                defs::REQUEST_SPAN_DURATION_SECONDS,
                defs::REQUEST_SPAN_DURATION_SECONDS_DESC,
                self.request_span_duration.samples(),
            ),
            gauge(
                defs::WORKERS,
                defs::WORKERS_DESC,
                self.stats.workers_number as f64,
            ),
            gauge(
                defs::REQUESTS_IN_PROGRESS,
                defs::REQUESTS_IN_PROGRESS_DESC,
                self.stats.requests_in_progress(),
            ),
            gauge(
                defs::IMAGES_IN_PROGRESS,
                defs::IMAGES_IN_PROGRESS_DESC,
                self.stats.images_in_progress(),
            ),
            gauge(
                defs::WORKERS_UTILIZATION,
                defs::WORKERS_UTILIZATION_DESC,
                self.stats.workers_utilization(),
            ),
            gauge(
                defs::VIPS_MEMORY_BYTES,
                defs::VIPS_MEMORY_BYTES_DESC,
                vips_stats::memory(),
            ),
            gauge(
                defs::VIPS_MAX_MEMORY_BYTES,
                defs::VIPS_MAX_MEMORY_BYTES_DESC,
                vips_stats::memory_highwater(),
            ),
            gauge(
                defs::VIPS_ALLOCS,
                defs::VIPS_ALLOCS_DESC,
                vips_stats::allocs(),
            ),
            Family {
                name: "promhttp_metric_handler_requests_total".to_owned(),
                help: "Total number of scrapes by HTTP status code.",
                kind: Kind::Counter,
                samples: self.scrapes_total.samples(),
            },
            Family {
                name: "promhttp_metric_handler_requests_in_flight".to_owned(),
                help: "Current number of scrapes being served.",
                kind: Kind::Gauge,
                samples: self.scrapes_in_flight.samples(),
            },
        ];
        families.extend(process::families());

        families.retain(|family| !family.samples.is_empty());
        families.sort_by(|a, b| a.name.cmp(&b.name));
        families
    }
}
