//! Passes the log records to OpenTelemetry (Go `otel/log_hook.go`).

use imgproxy_base::errctx::Result;
use imgproxy_logger::{Attr, Hook, Level, Record, Value, process_groups};
use imgproxy_monitoring_otel::{LogAttr, LogSink, LogValue};

/// The Go `slog` number of a level.
pub(crate) fn slog_level(level: Level) -> i64 {
    match level {
        Level::Debug => -4,
        Level::Info => 0,
        Level::Warn => 4,
        Level::Error => 8,
        Level::Critical => 16,
    }
}

/// The logger is locked while a hook runs, so nothing here logs.
pub(crate) struct LogHook(pub(crate) LogSink);

impl Hook for LogHook {
    fn enabled(&self, level: Level) -> bool {
        self.0.enabled(slog_level(level))
    }

    fn fire(&self, record: &Record, groups: &[Attr], _formatted: &[u8]) -> Result<()> {
        self.0.emit(
            record.time,
            slog_level(record.level),
            &record.message,
            attributes(record, groups),
        );
        Ok(())
    }
}

/// The attributes of the record are in the innermost group. Empty groups are
/// left out.
fn attributes(record: &Record, groups: &[Attr]) -> Vec<LogAttr> {
    let mut open: Vec<LogAttr> = Vec::new();
    let mut top = Vec::new();

    let attrs_of = |attrs: &[Attr]| attrs.iter().map(log_attr).collect::<Vec<_>>();
    for step in process_groups(groups) {
        if let Some(name) = step.name {
            open.push((name.to_owned().into(), LogValue::Group(Vec::new())));
        }
        innermost(&mut top, &mut open).extend(attrs_of(step.attrs));
    }
    innermost(&mut top, &mut open).extend(attrs_of(&record.attrs));

    while let Some((name, value)) = open.pop() {
        if !matches!(&value, LogValue::Group(attrs) if attrs.is_empty()) {
            innermost(&mut top, &mut open).push((name, value));
        }
    }
    top
}

fn innermost<'a>(top: &'a mut Vec<LogAttr>, open: &'a mut [LogAttr]) -> &'a mut Vec<LogAttr> {
    match open.last_mut() {
        Some((_, LogValue::Group(attrs))) => attrs,
        _ => top,
    }
}

fn log_attr(attr: &Attr) -> LogAttr {
    (attr.key.clone(), log_value(&attr.value))
}

fn log_value(value: &Value) -> LogValue {
    match value {
        Value::String(v) => LogValue::String(v.clone()),
        Value::Int(v) => LogValue::Int(*v),
        Value::Uint(v) => LogValue::Uint(*v),
        Value::Float(v) => LogValue::Float(*v),
        Value::Bool(v) => LogValue::Bool(*v),
        Value::Duration(v) => LogValue::Duration(*v),
        Value::Time(v) => LogValue::Time(*v),
        Value::Error(message) | Value::ErrorWithDocs { message, .. } => {
            LogValue::Error(message.clone())
        }
        // Go sends a slice as an array.
        Value::Any { text, .. } => LogValue::String(text.clone()),
        Value::Group(attrs) => LogValue::Group(attrs.iter().map(log_attr).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nests_groups() {
        let record = |attrs| Record::new(Level::Info, "message", attrs);
        let groups = [
            Attr::new("", vec![Attr::new("a", 1_i64)]),
            Attr::new("outer", Vec::new()),
            Attr::new("", vec![Attr::new("b", 2_i64)]),
            Attr::new("inner", Vec::new()),
        ];

        let got = attributes(&record(vec![Attr::new("c", 3_i64)]), &groups);
        assert_eq!(
            format!("{got:?}"),
            r#"[("a", Int(1)), ("outer", Group([("b", Int(2)), ("inner", Group([("c", Int(3))]))]))]"#
        );

        let got = attributes(&record(Vec::new()), &groups);
        assert_eq!(
            format!("{got:?}"),
            r#"[("a", Int(1)), ("outer", Group([("b", Int(2))]))]"#
        );
        assert!(attributes(&record(Vec::new()), &groups[3..]).is_empty());
    }
}
