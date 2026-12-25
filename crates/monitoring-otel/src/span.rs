use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use imgproxy_monitoring_format::{Field, flatten_metadata};
use opentelemetry::trace::{Status, TraceContextExt};
use opentelemetry::{Context, Key, KeyValue, Value};

use crate::sdk::AttributeLimits;

/// A span of a request. A clone is the same span.
#[derive(Clone)]
pub struct Span(Arc<Inner>);

struct Inner {
    cx: Context,
    /// `None` for a request.
    name: Option<String>,
    start: Instant,
    limits: AttributeLimits,
    state: Mutex<State>,
}

/// What the SDK gets when the span ends. Unlike the SDK of Go, the one of Rust
/// keeps all values of an attribute that is set twice, and does not replace the
/// message of an error status.
struct State {
    attributes: Vec<KeyValue>,
    status: Status,
}

impl Span {
    pub(crate) fn new(cx: Context, name: Option<String>, limits: AttributeLimits) -> Self {
        Self(Arc::new(Inner {
            cx,
            name,
            start: Instant::now(),
            limits,
            state: Mutex::new(State {
                attributes: Vec::new(),
                status: Status::Unset,
            }),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn context(&self) -> &Context {
        &self.0.cx
    }

    pub(crate) fn name(&self) -> Option<&str> {
        self.0.name.as_deref()
    }

    pub(crate) fn seconds(&self) -> f64 {
        self.0.start.elapsed().as_secs_f64()
    }

    pub(crate) fn set_attribute(&self, key: impl Into<Key>, value: impl Into<Value>) {
        if !self.0.cx.span().is_recording() {
            return;
        }

        let key = key.into();
        let mut value = value.into();
        if let (Value::String(s), Some(_)) = (&value, self.0.limits.value_length) {
            let mut s = s.as_str().to_owned();
            self.0.limits.truncate(&mut s);
            value = s.into();
        }

        let attributes = &mut self.state().attributes;
        match attributes.iter_mut().find(|kv| kv.key == key) {
            Some(kv) => kv.value = value,
            None => attributes.push(KeyValue::new(key, value)),
        }
    }

    pub(crate) fn set_status(&self, status: Status) {
        let state = &mut self.state().status;
        let rank = |status: &Status| match status {
            Status::Unset => 0,
            Status::Error { .. } => 1,
            Status::Ok => 2,
        };
        if rank(&status) >= rank(state) {
            *state = status;
        }
    }

    pub(crate) fn end(&self) {
        let mut state = self.state();
        let span = self.0.cx.span();
        span.set_attributes(std::mem::take(&mut state.attributes));
        span.set_status(state.status.clone());
        span.end();
    }

    pub(crate) fn set_metadata(&self, key: &str, value: &imgproxy_meta::Value) {
        flatten_metadata(key, value, |key, value| match value {
            Field::Bool(v) => self.set_attribute(key, v),
            Field::Int(v) => self.set_attribute(key, v),
            Field::Float(v) => self.set_attribute(key, v),
            Field::Str(v) => self.set_attribute(key, v.to_owned()),
            Field::Option(v) => self.set_attribute(key, v.repr().to_text()),
        });
    }
}
