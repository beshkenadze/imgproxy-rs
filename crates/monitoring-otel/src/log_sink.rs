//! Go `log_hook.go` and the `otelslog` bridge.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use opentelemetry::logs::{AnyValue, LogRecord, Logger, LoggerProvider, Severity};
use opentelemetry::{InstrumentationScope, Key};
use opentelemetry_sdk::logs::{SdkLogger, SdkLoggerProvider};
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio_util::sync::DropGuard;

use crate::sdk::AttributeLimits;

/// The Go `slog` level from which on the logs are sent at once.
const LEVEL_CRITICAL: i64 = 16;

pub type LogAttr = (Cow<'static, str>, LogValue);

/// The value of a log attribute, like Go `slog.Value`.
#[derive(Clone, Debug)]
pub enum LogValue {
    String(String),
    Int(i64),
    Uint(u64),
    Float(f64),
    Bool(bool),
    Duration(Duration),
    Time(SystemTime),
    /// The message of an error.
    Error(String),
    Group(Vec<LogAttr>),
}

/// Exports logs to OpenTelemetry.
#[derive(Clone)]
pub struct LogSink {
    provider: SdkLoggerProvider,
    logger: Arc<SdkLogger>,
    level: i64,
    limits: AttributeLimits,
    /// The last field: dropping the provider sends what is left. The hook of
    /// the logger outlives a failed start, and Go still exports its error.
    _stop_exports: Arc<DropGuard>,
}

impl LogSink {
    pub(crate) fn new(
        provider: SdkLoggerProvider,
        logger_name: String,
        level: i64,
        limits: AttributeLimits,
        stop_exports: Arc<DropGuard>,
    ) -> Self {
        let scope = InstrumentationScope::builder(logger_name).build();
        Self {
            logger: Arc::new(provider.logger_with_scope(scope)),
            provider,
            level,
            limits,
            _stop_exports: stop_exports,
        }
    }

    /// Whether logs of this Go `slog` level are exported.
    pub fn enabled(&self, level: i64) -> bool {
        level >= self.level
    }

    /// `level` is a Go `slog` level. `attrs` also has the attributes of the
    /// handler, and its groups as nested [`LogValue::Group`]s.
    ///
    /// Blocks for critical logs until they are sent, 5 seconds at most.
    pub fn emit(&self, time: SystemTime, level: i64, message: &str, attrs: Vec<LogAttr>) {
        let mut error = None;
        let mut attrs = self.convert_attrs(attrs, Some(&mut error));

        // The SDK of Go derives this attribute. Its `exception.type` is not
        // ported: the logger does not keep the types of errors.
        if let Some(mut message) = error
            && !attrs
                .iter()
                .any(|(key, _)| key.as_str() == "exception.message")
        {
            self.limits.truncate(&mut message);
            attrs.push((Key::new("exception.message"), message.into()));
        }
        attrs.truncate(self.limits.count.unwrap_or(usize::MAX));

        let mut record = self.logger.create_log_record();
        record.set_timestamp(time);
        record.set_body(message.to_owned().into());
        // Go has no OpenTelemetry severity for critical logs, either.
        if let Some(severity) = severity(level) {
            record.set_severity_number(severity);
        }
        record.set_severity_text(severity_text(level));
        record.add_attributes(attrs);
        self.logger.emit(record);

        if level >= LEVEL_CRITICAL {
            // A blocked worker keeps its tasks to itself, unless the runtime
            // knows that it blocks.
            let is_worker = Handle::try_current()
                .is_ok_and(|rt| rt.runtime_flavor() == RuntimeFlavor::MultiThread);
            let _ = if is_worker {
                tokio::task::block_in_place(|| self.provider.force_flush())
            } else {
                self.provider.force_flush()
            };
        }
    }

    /// At the top level, an error does not become an attribute: `error` gets
    /// the last one.
    fn convert_attrs(
        &self,
        attrs: Vec<LogAttr>,
        mut error: Option<&mut Option<String>>,
    ) -> Vec<(Key, AnyValue)> {
        let mut result = Vec::with_capacity(attrs.len());
        for (key, value) in attrs {
            match (value, &mut error) {
                (LogValue::Error(message), Some(error)) => **error = Some(message),
                (LogValue::Group(attrs), _) if key.is_empty() => {
                    result.extend(self.convert_attrs(attrs, error.as_deref_mut()));
                }
                (value, _) => {
                    let value = self.convert(value);
                    set(&mut result, Key::from(key), value);
                }
            }
        }
        result
    }

    fn convert(&self, value: LogValue) -> AnyValue {
        match value {
            LogValue::String(mut s) | LogValue::Error(mut s) => {
                self.limits.truncate(&mut s);
                s.into()
            }
            LogValue::Int(n) => n.into(),
            LogValue::Uint(n) => {
                i64::try_from(n).map_or_else(|_| AnyValue::Double(n as f64), AnyValue::Int)
            }
            LogValue::Float(n) => n.into(),
            LogValue::Bool(b) => b.into(),
            LogValue::Duration(d) => nanos(d),
            LogValue::Time(t) => nanos(t.duration_since(UNIX_EPOCH).unwrap_or_default()),
            LogValue::Group(attrs) => AnyValue::Map(Box::new(
                self.convert_attrs(attrs, None).into_iter().collect(),
            )),
        }
    }
}

fn nanos(d: Duration) -> AnyValue {
    AnyValue::Int(i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

/// Keeps one attribute per key: the last value at the place of the first one.
fn set(attrs: &mut Vec<(Key, AnyValue)>, key: Key, value: AnyValue) {
    match attrs.iter_mut().find(|(k, _)| *k == key) {
        Some((_, v)) => *v = value,
        None => attrs.push((key, value)),
    }
}

/// The levels of Go `slog` are four apart, like the ones of OpenTelemetry.
fn severity(level: i64) -> Option<Severity> {
    match level {
        ..0 => Some(Severity::Debug),
        0..4 => Some(Severity::Info),
        4..8 => Some(Severity::Warn),
        8..LEVEL_CRITICAL => Some(Severity::Error),
        _ => None,
    }
}

fn severity_text(level: i64) -> &'static str {
    match level {
        ..0 => "DEBUG",
        0..4 => "INFO",
        4..8 => "WARN",
        8..LEVEL_CRITICAL => "ERROR",
        _ => "ERROR+8",
    }
}
