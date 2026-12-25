//! Port of the Go `monitoring/stats` package.

use std::sync::atomic::{AtomicI64, Ordering};

/// Thread-safe counters.
#[derive(Debug, Default)]
pub struct Stats {
    requests_in_progress: AtomicI64,
    images_in_progress: AtomicI64,
    pub workers_number: i64,
}

impl Stats {
    pub fn new(workers_number: i64) -> Self {
        Self {
            workers_number,
            ..Self::default()
        }
    }

    pub fn requests_in_progress(&self) -> f64 {
        self.requests_in_progress.load(Ordering::Relaxed) as f64
    }

    pub fn inc_requests_in_progress(&self) {
        self.requests_in_progress.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_requests_in_progress(&self) {
        self.requests_in_progress.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn images_in_progress(&self) -> f64 {
        self.images_in_progress.load(Ordering::Relaxed) as f64
    }

    pub fn inc_images_in_progress(&self) {
        self.images_in_progress.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_images_in_progress(&self) {
        self.images_in_progress.fetch_sub(1, Ordering::Relaxed);
    }

    /// In percent.
    pub fn workers_utilization(&self) -> f64 {
        if self.workers_number == 0 {
            return 0.0;
        }
        self.requests_in_progress() / self.workers_number as f64 * 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts() {
        let stats = Stats::new(4);
        stats.inc_requests_in_progress();
        stats.inc_requests_in_progress();
        stats.dec_requests_in_progress();
        stats.inc_images_in_progress();
        stats.dec_images_in_progress();

        assert_eq!(stats.requests_in_progress(), 1.0);
        assert_eq!(stats.images_in_progress(), 0.0);
        assert_eq!(stats.workers_utilization(), 25.0);
    }

    #[test]
    fn utilization_without_workers() {
        let stats = Stats::new(0);
        stats.inc_requests_in_progress();

        assert_eq!(stats.workers_utilization(), 0.0);
    }
}
