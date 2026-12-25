//! The dynamic logging API, the counterpart of Go's `slog.LogAttrs`: for log
//! lines whose attributes are not known at compile time, such as the access
//! log. Static log lines use `tracing` macros; the logger turns their events
//! into the same records.
//!
//! This file is a contract between crates: extend it, but do not rename or
//! remove what is here.

use std::borrow::Cow;
use std::fmt;
use std::time::{Duration, SystemTime};

use imgproxy_base::errctx;

use crate::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
    /// Go `logger.LevelCritical`.
    Critical,
}

/// The kinds of attribute values that the Go formatters tell apart.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    String(String),
    Int(i64),
    Uint(u64),
    Float(f64),
    Bool(bool),
    Duration(Duration),
    Time(SystemTime),
    /// Go `slog.Any` with an `error`: its message.
    Error(String),
    /// An error with a docs URL. Under the top-level key `error` the URL is
    /// logged too, as `error_docs_url`.
    ErrorWithDocs {
        message: String,
        docs_url: String,
    },
    Group(Vec<Attr>),
    /// Go `slog.Any` with a slice, a map or a struct, already rendered: the
    /// `%+v` form for the text formats and `json.Marshal` for the JSON ones.
    Any {
        text: String,
        json: String,
    },
}

impl Value {
    /// `slog` drops such groups when it builds a record or a parent group.
    pub(crate) fn is_empty_group(&self) -> bool {
        match self {
            Self::Group(attrs) => attrs.iter().all(|attr| attr.value.is_empty_group()),
            _ => false,
        }
    }
}

/// Go `slog.Value.String`.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(v) | Self::Error(v) => f.write_str(v),
            Self::ErrorWithDocs { message, .. } => f.write_str(message),
            Self::Any { text, .. } => f.write_str(text),
            Self::Int(v) => v.fmt(f),
            Self::Uint(v) => v.fmt(f),
            Self::Float(v) => f.write_str(&text::format_float(*v)),
            Self::Bool(v) => v.fmt(f),
            Self::Duration(v) => f.write_str(&text::format_duration(*v)),
            Self::Time(v) => f.write_str(&text::format_time(*v, "%Y-%m-%d %H:%M:%S%.f %z %Z")),
            Self::Group(attrs) => {
                f.write_str("[")?;
                for (i, attr) in attrs.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{}={}", attr.key, attr.value)?;
                }
                f.write_str("]")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attr {
    pub key: Cow<'static, str>,
    pub value: Value,
}

impl Attr {
    pub fn new(key: impl Into<Cow<'static, str>>, value: impl Into<Value>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

/// A log record (Go `slog.Record`).
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub time: SystemTime,
    pub level: Level,
    pub message: String,
    pub attrs: Vec<Attr>,
}

impl Record {
    pub fn new(level: Level, message: impl Into<String>, attrs: Vec<Attr>) -> Self {
        Self {
            time: SystemTime::now(),
            level,
            message: message.into(),
            attrs,
        }
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<u64> for Value {
    fn from(v: u64) -> Self {
        Self::Uint(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<Duration> for Value {
    fn from(v: Duration) -> Self {
        Self::Duration(v)
    }
}

impl From<SystemTime> for Value {
    fn from(v: SystemTime) -> Self {
        Self::Time(v)
    }
}

impl From<Vec<Attr>> for Value {
    fn from(v: Vec<Attr>) -> Self {
        Self::Group(v)
    }
}

/// Go `slog.Any` with an `errctx.Error`.
impl From<&errctx::Error> for Value {
    fn from(err: &errctx::Error) -> Self {
        let message = err.to_string();

        match err.docs_url() {
            "" => Self::Error(message),
            docs_url => Self::ErrorWithDocs {
                message,
                docs_url: docs_url.to_owned(),
            },
        }
    }
}
