use std::fs;

use imgproxy_errorreport_common::{self as common, Frame, Report, frames};
use jiff::Timestamp;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::Config;

/// Makes the notice that the Go SDK sends for an error.
pub(crate) struct NoticeBuilder {
    key: String,
    env: String,
    root: String,
    hostname: String,
}

impl NoticeBuilder {
    pub(crate) fn new(config: &Config) -> Self {
        Self {
            key: config.key.clone(),
            env: config.env.clone(),
            root: config.root.clone(),
            hostname: config.hostname.clone(),
        }
    }

    pub(crate) fn build(&self, report: &Report) -> Value {
        let backtrace: Vec<_> = frames(&report.err).iter().map(|f| self.frame(f)).collect();

        json!({
            "api_key": self.key,
            "notifier": {
                "name": "honeybadger",
                "url": "https://github.com/honeybadger-io/honeybadger-go",
                "version": "0.9.0",
            },
            "error": {
                "token": Uuid::new_v4().to_string(),
                "message": report.err.to_string(),
                "class": report.err.error_type(),
                "tags": null,
                "backtrace": backtrace,
                "fingerprint": "",
            },
            "request": {
                "context": {},
                "params": null,
                "cgi_data": cgi_data(report),
                // Go imgproxy passes the URL as a pointer, which the SDK ignores.
                "url": "",
            },
            "server": {
                "project_root": self.root,
                "environment_name": self.env,
                "hostname": self.hostname,
                "time": Timestamp::now().to_string(),
                "pid": std::process::id(),
                "stats": stats(),
            },
        })
    }

    fn frame(&self, frame: &Frame) -> Value {
        let file = match frame.file.strip_prefix(&self.root) {
            Some(rest) if !self.root.is_empty() => format!("[PROJECT_ROOT]{rest}"),
            _ => frame.file.clone(),
        };

        json!({
            "number": frame.line.to_string(),
            "file": file,
            "method": frame.function,
        })
    }
}

/// The headers, and the metadata without a prefix.
fn cgi_data(report: &Report) -> Map<String, Value> {
    let key = |name: &str| name.to_uppercase().replace(['-', ' '], "_");

    let headers = report
        .req
        .as_deref()
        .map(common::headers)
        .unwrap_or_default();

    headers
        .into_iter()
        .filter_map(|(name, values)| {
            let value = values.into_iter().next()?;
            Some((format!("HTTP_{}", key(&name)), value.into()))
        })
        .chain(report.meta_json().into_iter().map(|(k, v)| (key(&k), v)))
        .collect()
}

/// The state of the machine, only on Linux: Go asks other systems through
/// calls that need `unsafe`.
fn stats() -> Value {
    json!({
        "mem": fs::read_to_string("/proc/meminfo").ok().and_then(|s| parse_meminfo(&s)),
        "load": fs::read_to_string("/proc/loadavg").ok().and_then(|s| parse_loadavg(&s)),
    })
}

/// In kilobytes, as in the file.
fn parse_meminfo(text: &str) -> Option<Value> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|value| value.trim().trim_end_matches(" kB").parse::<f64>().ok())
    };

    let total = field("MemTotal")?;
    let free = field("MemFree").unwrap_or(0.0);
    let buffers = field("Buffers").unwrap_or(0.0);
    let cached = field("Cached").unwrap_or(0.0) + field("SReclaimable").unwrap_or(0.0);

    Some(json!({
        "total": total,
        "free": free,
        "buffers": buffers,
        "cached": cached,
        "free_total": free + buffers + cached,
    }))
}

fn parse_loadavg(text: &str) -> Option<Value> {
    let mut values = text.split_whitespace().map(|v| v.parse::<f64>().ok());

    Some(json!({
        "one": values.next()??,
        "five": values.next()??,
        "fifteen": values.next()??,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_stats_of_linux() {
        let meminfo = "MemTotal:       100 kB\nMemFree:         10 kB\nBuffers:          5 kB\n\
                       Cached:          20 kB\nSwapCached:       7 kB\nSReclaimable:     3 kB\n";
        assert_eq!(
            parse_meminfo(meminfo).unwrap(),
            json!({"total": 100.0, "free": 10.0, "buffers": 5.0, "cached": 23.0, "free_total": 38.0})
        );
        assert_eq!(
            parse_loadavg("0.50 1.25 2.00 1/100 42\n").unwrap(),
            json!({"one": 0.5, "five": 1.25, "fifteen": 2.0})
        );
        assert!(parse_loadavg("").is_none());
    }
}
