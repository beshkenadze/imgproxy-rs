use std::sync::Arc;

use imgproxy_monitoring_defs as defs;
use imgproxy_monitoring_stats::Stats;
use imgproxy_vips::stats as vips_stats;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, Meter};

/// The metrics of the requests.
pub(crate) struct Metrics {
    requests_total: Counter<u64>,
    status_codes_total: Counter<u64>,
    errors_total: Counter<u64>,
    request_duration: Histogram<f64>,
    request_span_duration: Histogram<f64>,
}

impl Metrics {
    /// Also registers the gauges. The Go runtime ones are not ported.
    pub fn new(meter: &Meter, stats: Arc<Stats>) -> Self {
        let counter = |name, description| {
            meter
                .u64_counter(name)
                .with_unit("1")
                .with_description(description)
                .build()
        };
        let histogram = |name, description| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .build()
        };

        let metrics = Self {
            requests_total: counter(defs::REQUESTS_TOTAL, defs::REQUESTS_TOTAL_DESC),
            status_codes_total: counter(defs::STATUS_CODES_TOTAL, defs::STATUS_CODES_TOTAL_DESC),
            errors_total: counter(defs::ERRORS_TOTAL, defs::ERRORS_TOTAL_DESC),
            request_duration: histogram(
                defs::REQUEST_DURATION_SECONDS,
                defs::REQUEST_DURATION_SECONDS_DESC,
            ),
            request_span_duration: histogram(
                defs::REQUEST_SPAN_DURATION_SECONDS,
                defs::REQUEST_SPAN_DURATION_SECONDS_DESC,
            ),
        };

        let workers = i64_try(stats.workers_number);
        int_gauge(meter, defs::WORKERS, "1", defs::WORKERS_DESC, move || {
            Some(workers)
        });

        let gauge = |name, unit, description, value: Box<dyn Fn() -> f64 + Send + Sync>| {
            meter
                .f64_observable_gauge(name)
                .with_unit(unit)
                .with_description(description)
                .with_callback(move |observer| observer.observe(value(), &[]))
                .build();
        };
        let s = Arc::clone(&stats);
        gauge(
            defs::REQUESTS_IN_PROGRESS,
            "1",
            defs::REQUESTS_IN_PROGRESS_DESC,
            Box::new(move || s.requests_in_progress()),
        );
        let s = Arc::clone(&stats);
        gauge(
            defs::IMAGES_IN_PROGRESS,
            "1",
            defs::IMAGES_IN_PROGRESS_DESC,
            Box::new(move || s.images_in_progress()),
        );
        gauge(
            defs::WORKERS_UTILIZATION,
            "%",
            defs::WORKERS_UTILIZATION_DESC,
            Box::new(move || stats.workers_utilization()),
        );
        gauge(
            defs::VIPS_MEMORY_BYTES,
            "By",
            defs::VIPS_MEMORY_BYTES_DESC,
            Box::new(vips_stats::memory),
        );
        gauge(
            defs::VIPS_MAX_MEMORY_BYTES,
            "By",
            defs::VIPS_MAX_MEMORY_BYTES_DESC,
            Box::new(vips_stats::memory_highwater),
        );
        gauge(
            defs::VIPS_ALLOCS,
            "1",
            defs::VIPS_ALLOCS_DESC,
            Box::new(vips_stats::allocs),
        );

        int_gauge(
            meter,
            defs::PROCESS_RESIDENT_MEMORY_BYTES,
            "By",
            defs::PROCESS_RESIDENT_MEMORY_BYTES_DESC,
            || process_memory("VmRSS:"),
        );
        int_gauge(
            meter,
            defs::PROCESS_VIRTUAL_MEMORY_BYTES,
            "By",
            defs::PROCESS_VIRTUAL_MEMORY_BYTES_DESC,
            || process_memory("VmSize:"),
        );

        metrics
    }

    pub fn request(&self) {
        self.requests_total.add(1, &[]);
    }

    pub fn status_code(&self, status_code: u16) {
        self.status_codes_total
            .add(1, &[KeyValue::new("status", status_code.to_string())]);
    }

    pub fn error(&self, err_type: &str) {
        self.errors_total
            .add(1, &[KeyValue::new("type", err_type.to_owned())]);
    }

    pub fn request_duration(&self, seconds: f64) {
        self.request_duration.record(seconds, &[]);
    }

    pub fn span_duration(&self, span: &str, seconds: f64) {
        self.request_span_duration
            .record(seconds, &[KeyValue::new("span", span.to_owned())]);
    }
}

fn i64_try(value: impl TryInto<i64>) -> i64 {
    value.try_into().unwrap_or(i64::MAX)
}

fn int_gauge(
    meter: &Meter,
    name: &'static str,
    unit: &'static str,
    description: &'static str,
    value: impl Fn() -> Option<i64> + Send + Sync + 'static,
) {
    meter
        .i64_observable_gauge(name)
        .with_unit(unit)
        .with_description(description)
        .with_callback(move |observer| {
            if let Some(value) = value() {
                observer.observe(value, &[]);
            }
        })
        .build();
}

/// Linux only: elsewhere there is no safe way to ask the system.
fn process_memory(field: &str) -> Option<i64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: i64 = status
        .lines()
        .find_map(|line| line.strip_prefix(field))?
        .trim()
        .strip_suffix("kB")?
        .trim()
        .parse()
        .ok()?;
    Some(kib * 1024)
}
