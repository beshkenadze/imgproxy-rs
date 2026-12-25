use std::collections::HashMap;
use std::fmt::Display;
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use time::macros::format_description;

/// Like Go, the messages of the tracer have the level `info`.
fn print(level: &str, message: impl Display) {
    tracing::info!(
        "Datadog Tracer v{} {level}: {message}",
        imgproxy_base::VERSION
    );
}

pub(crate) fn info(message: impl Display) {
    print("INFO", message);
}

pub(crate) fn warn(message: impl Display) {
    print("WARN", message);
}

/// The most errors of one kind that are counted.
const ERROR_LIMIT: u64 = 200;

struct Report {
    message: String,
    first: OffsetDateTime,
    count: u64,
}

/// Reports the errors of one kind once in `rate`.
pub(crate) struct ErrorLog {
    rate: Duration,
    since: Option<Instant>,
    reports: HashMap<&'static str, Report>,
}

impl ErrorLog {
    pub(crate) fn new(rate: Duration) -> Self {
        Self {
            rate,
            since: None,
            reports: HashMap::new(),
        }
    }

    pub(crate) fn error(&mut self, kind: &'static str, message: impl Display) {
        let report = self.reports.entry(kind).or_insert_with(|| Report {
            message: message.to_string(),
            first: OffsetDateTime::now_utc(),
            count: 0,
        });
        report.count = (report.count + 1).min(ERROR_LIMIT + 1);
        self.since.get_or_insert_with(Instant::now);
        self.flush_due();
    }

    pub(crate) fn flush_due(&mut self) {
        if self.since.is_some_and(|since| since.elapsed() >= self.rate) {
            self.flush();
        }
    }

    pub(crate) fn flush(&mut self) {
        self.since = None;
        for (_, report) in self.reports.drain() {
            print("ERROR", report.text());
        }
    }
}

impl Report {
    fn text(&self) -> String {
        let format = format_description!(
            "[day] [month repr:short] [year repr:last_two] [hour]:[minute] UTC"
        );
        let first = self.first.format(format).unwrap_or_default();
        let message = &self.message;
        match self.count {
            1 => format!("{message} (occurred: {first})"),
            n => format!(
                "{message}, {}{} additional messages skipped (first occurrence: {first})",
                (n - 1).min(ERROR_LIMIT),
                if n > ERROR_LIMIT { "+" } else { "" },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_errors() {
        let mut log = ErrorLog::new(Duration::from_secs(60));
        let text = |log: &ErrorLog| log.reports["lost"].text();

        log.error("lost", "lost 1 traces");
        assert!(text(&log).starts_with("lost 1 traces (occurred: "));
        log.error("lost", "lost 2 traces");
        assert!(text(&log).starts_with("lost 1 traces, 1 additional messages skipped (first"));
        for _ in 0..300 {
            log.error("lost", "lost 2 traces");
        }
        assert!(text(&log).starts_with("lost 1 traces, 200+ additional"));

        log.flush();
        assert!(log.reports.is_empty());

        let mut log = ErrorLog::new(Duration::ZERO);
        log.error("lost", "lost 1 traces");
        assert!(log.reports.is_empty());
    }
}
