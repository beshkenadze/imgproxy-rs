use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use imgproxy_monitoring_format::{Field, flatten_metadata};
use imgproxy_options::Repr;

use crate::trace::{Trace, TraceId};

type Key = Cow<'static, str>;

/// Why a span has another service than the tracer.
const SOURCE_MANUAL: &str = "m";
pub(crate) const SOURCE_MAPPING: &str = "opt.mapping";

/// What the agent gets.
#[derive(Clone, Debug, Default)]
pub(crate) struct SpanData {
    pub(crate) name: Key,
    pub(crate) service: String,
    pub(crate) service_source: &'static str,
    pub(crate) resource: Key,
    pub(crate) span_type: Key,
    /// In nanoseconds since the Unix epoch.
    pub(crate) start: i64,
    pub(crate) duration: i64,
    pub(crate) meta: BTreeMap<Key, String>,
    pub(crate) metrics: BTreeMap<Key, f64>,
    pub(crate) span_id: u64,
    pub(crate) trace_id: u64,
    pub(crate) parent_id: u64,
    pub(crate) error: bool,
}

impl SpanData {
    pub(crate) fn set_meta(&mut self, key: impl Into<Key>, value: impl Into<String>) {
        let (key, value) = (key.into(), value.into());
        self.metrics.remove(&key);
        match &*key {
            "span.name" => self.name = value.into(),
            "service.name" => {
                self.service = value;
                self.service_source = SOURCE_MANUAL;
            }
            "resource.name" => self.resource = value.into(),
            "span.type" => self.span_type = value.into(),
            _ => {
                self.meta.insert(key, value);
            }
        }
    }

    pub(crate) fn set_metric(&mut self, key: impl Into<Key>, value: f64) {
        let key = key.into();
        self.meta.remove(&key);
        self.metrics.insert(key, value);
    }

    fn set_json(&mut self, key: String, value: &serde_json::Value) {
        match value {
            serde_json::Value::Number(v) => self.set_metric(key, v.as_f64().unwrap_or_default()),
            serde_json::Value::String(v) => self.set_meta(key, v.clone()),
            v => self.set_meta(key, v.to_string()),
        }
    }

    fn set_field(&mut self, key: String, value: Field) {
        match value {
            Field::Bool(v) => self.set_meta(key, v.to_string()),
            Field::Int(v) => self.set_metric(key, v as f64),
            Field::Float(v) => self.set_metric(key, v),
            Field::Str(v) => self.set_meta(key, v),
            Field::Option(v) => match v.repr() {
                Repr::Other(text) => match v.to_json() {
                    // Go adds a tag for each item of a slice.
                    serde_json::Value::Array(items) => {
                        for (i, item) in items.iter().enumerate() {
                            self.set_json(format!("{key}.{i}"), item);
                        }
                    }
                    _ => self.set_meta(key, text),
                },
                repr => self.set_meta(key, repr.to_text()),
            },
        }
    }
}

/// A span of a request. A clone is the same span.
#[derive(Clone)]
pub struct Span(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub(crate) trace: Arc<Mutex<Trace>>,
    pub(crate) trace_id: TraceId,
    pub(crate) span_id: u64,
    pub(crate) origin: String,
    pub(crate) baggage: Arc<BTreeMap<String, String>>,
    /// The index of the span in its chunk.
    pub(crate) index: usize,
    pub(crate) started: Instant,
    state: Mutex<State>,
}

struct State {
    data: SpanData,
    finished: bool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Span {
    pub(crate) fn new(
        trace: Arc<Mutex<Trace>>,
        trace_id: TraceId,
        origin: String,
        baggage: Arc<BTreeMap<String, String>>,
        index: usize,
        started: Instant,
        data: SpanData,
    ) -> Self {
        Self(Arc::new(Inner {
            trace,
            trace_id,
            span_id: data.span_id,
            origin,
            baggage,
            index,
            started,
            state: Mutex::new(State {
                data,
                finished: false,
            }),
        }))
    }

    /// Does nothing after the end of the span.
    pub(crate) fn update(&self, f: impl FnOnce(&mut SpanData)) {
        let mut state = lock(&self.0.state);
        if !state.finished {
            f(&mut state.data);
        }
    }

    pub(crate) fn set_metadata(&self, key: &str, value: &imgproxy_meta::Value) {
        self.update(|data| flatten_metadata(key, value, |key, v| data.set_field(key, v)));
    }

    /// The service and its source, which the children inherit.
    pub(crate) fn service(&self) -> (String, &'static str) {
        let state = lock(&self.0.state);
        (state.data.service.clone(), state.data.service_source)
    }

    /// Returns the data only once.
    pub(crate) fn take(&self) -> Option<SpanData> {
        let mut state = lock(&self.0.state);
        if state.finished {
            return None;
        }
        state.finished = true;
        let data = std::mem::take(&mut state.data);
        state.data.service.clone_from(&data.service);
        state.data.service_source = data.service_source;
        Some(data)
    }
}
