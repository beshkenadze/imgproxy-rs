//! The metric types of the Go `client_golang` that the backend needs.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Go `prometheus.DefBuckets`.
const BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Family {
    pub name: String,
    pub help: &'static str,
    pub kind: Kind,
    pub samples: Vec<Sample>,
}

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Counter,
    Gauge,
    Histogram,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
            Self::Histogram => "histogram",
        }
    }
}

#[derive(Default)]
pub(crate) struct Sample {
    pub suffix: &'static str,
    pub label: Option<(&'static str, String)>,
    /// The upper bound of a histogram bucket.
    pub le: Option<f64>,
    pub value: f64,
}

impl Sample {
    pub fn value(value: f64) -> Vec<Self> {
        vec![Self {
            value,
            ..Self::default()
        }]
    }
}

#[derive(Default)]
pub(crate) struct Counter(AtomicU64);

impl Counter {
    pub fn inc(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    pub fn samples(&self) -> Vec<Sample> {
        Sample::value(self.0.load(Ordering::Relaxed) as f64)
    }
}

#[derive(Default)]
pub(crate) struct Gauge(AtomicI64);

impl Gauge {
    pub fn add(&self, v: i64) {
        self.0.fetch_add(v, Ordering::Relaxed);
    }

    pub fn samples(&self) -> Vec<Sample> {
        Sample::value(self.0.load(Ordering::Relaxed) as f64)
    }
}

/// A counter with one label. A series appears when it is first used.
pub(crate) struct CounterVec {
    label: &'static str,
    series: Mutex<BTreeMap<String, u64>>,
}

impl CounterVec {
    pub fn new(label: &'static str) -> Self {
        Self {
            label,
            series: Mutex::default(),
        }
    }

    pub fn add(&self, value: &str, n: u64) {
        let mut series = lock(&self.series);
        match series.get_mut(value) {
            Some(count) => *count += n,
            None => {
                series.insert(value.to_owned(), n);
            }
        }
    }

    pub fn samples(&self) -> Vec<Sample> {
        lock(&self.series)
            .iter()
            .map(|(value, count)| Sample {
                label: Some((self.label, value.clone())),
                value: *count as f64,
                ..Sample::default()
            })
            .collect()
    }
}

#[derive(Default)]
pub(crate) struct Histogram(Mutex<HistogramData>);

#[derive(Default)]
struct HistogramData {
    buckets: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
}

impl Histogram {
    pub fn observe(&self, v: f64) {
        let mut data = lock(&self.0);
        if let Some(i) = BUCKETS.iter().position(|bound| v <= *bound) {
            data.buckets[i] += 1;
        }
        data.count += 1;
        data.sum += v;
    }

    pub fn samples(&self, label: Option<(&'static str, &str)>) -> Vec<Sample> {
        let data = lock(&self.0);
        let sample = |suffix, le, value| Sample {
            suffix,
            label: label.map(|(name, value)| (name, value.to_owned())),
            le,
            value,
        };

        let mut cumulative = 0;
        let mut samples: Vec<Sample> = BUCKETS
            .iter()
            .zip(data.buckets)
            .map(|(bound, n)| {
                cumulative += n;
                sample("_bucket", Some(*bound), cumulative as f64)
            })
            .collect();

        let count = data.count as f64;
        samples.push(sample("_bucket", Some(f64::INFINITY), count));
        samples.push(sample("_sum", None, data.sum));
        samples.push(sample("_count", None, count));
        samples
    }
}

/// A histogram with one label.
pub(crate) struct HistogramVec {
    label: &'static str,
    series: Mutex<BTreeMap<String, Arc<Histogram>>>,
}

impl HistogramVec {
    pub fn new(label: &'static str) -> Self {
        Self {
            label,
            series: Mutex::default(),
        }
    }

    pub fn with(&self, value: String) -> Arc<Histogram> {
        Arc::clone(lock(&self.series).entry(value).or_default())
    }

    pub fn samples(&self) -> Vec<Sample> {
        lock(&self.series)
            .iter()
            .flat_map(|(value, histogram)| histogram.samples(Some((self.label, value))))
            .collect()
    }
}

/// Records the time since its creation when it is dropped.
#[must_use = "the duration is recorded when this value is dropped"]
pub struct Timer {
    histogram: Arc<Histogram>,
    start: Instant,
}

impl Timer {
    pub(crate) fn new(histogram: Arc<Histogram>) -> Self {
        Self {
            histogram,
            start: Instant::now(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.histogram.observe(self.start.elapsed().as_secs_f64());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_bounds_are_inclusive() {
        let h = Histogram::default();
        for v in [0.005, 0.006, 10.0, 11.0] {
            h.observe(v);
        }

        let samples = h.samples(None);
        let values: Vec<f64> = samples.iter().map(|s| s.value).collect();
        assert_eq!(
            values,
            [
                1.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 3.0, 4.0, 21.011, 4.0
            ]
        );
    }
}
