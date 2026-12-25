//! Go `contrib/propagators`: `autoprop`, `b3`, `jaeger` and `ot`. The B3 crate for
//! Rust loses the debug flag and sends the headers of both encodings.

use std::fmt::Debug;
use std::str::FromStr;
use std::sync::LazyLock;

use http::{HeaderMap, HeaderName, HeaderValue};
use imgproxy_base::errctx::{Error, Result};
use opentelemetry::baggage::{Baggage, BaggageExt, KeyValueMetadata};
use opentelemetry::propagation::text_map_propagator::FieldIter;
use opentelemetry::propagation::{Extractor, Injector, TextMapPropagator};
use opentelemetry::trace::{SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState};
use opentelemetry::{Context, Key, StringValue};
use opentelemetry_aws::trace::XrayPropagator;
use opentelemetry_sdk::propagation::BaggagePropagator;

#[derive(Debug)]
pub(crate) struct Propagator(Vec<Box<dyn TextMapPropagator + Send + Sync>>);

impl Propagator {
    /// Go `autoprop.TextMapPropagator`: `none` turns the others off.
    pub fn new(names: &[String]) -> Result<Self> {
        if names.iter().any(|name| name == "none") {
            return Ok(Self(Vec::new()));
        }

        let mut propagators = Vec::<Box<dyn TextMapPropagator + Send + Sync>>::new();
        let mut unknown = Vec::new();
        for (i, name) in names.iter().enumerate() {
            if names[..i].contains(name) && !unknown.contains(&name.as_str()) {
                continue;
            }
            propagators.push(match name.as_str() {
                "tracecontext" => Box::new(TraceContext),
                "baggage" => Box::new(BaggagePropagator::new()),
                "b3" => Box::new(B3 { multi: false }),
                "b3multi" => Box::new(B3 { multi: true }),
                "jaeger" => Box::new(Jaeger),
                "xray" => Box::new(XrayPropagator::default()),
                "ottrace" => Box::new(OtTrace),
                name => {
                    unknown.push(name);
                    continue;
                }
            });
        }

        if !unknown.is_empty() {
            return Err(Error::text(format!(
                "unknown propagator: {}",
                unknown.join(",")
            )));
        }
        Ok(Self(propagators))
    }

    pub fn extract(&self, headers: &HeaderMap) -> Context {
        let headers = Headers::new(headers);
        self.0.iter().fold(Context::new(), |cx, propagator| {
            propagator.extract_with_context(&cx, &headers)
        })
    }

    pub fn inject(&self, cx: &Context, headers: &mut HeaderMap) {
        for propagator in &self.0 {
            propagator.inject_context(cx, &mut HeadersMut(headers));
        }
    }
}

const TRACEPARENT: &str = "traceparent";
const TRACESTATE: &str = "tracestate";

struct Headers<'a> {
    headers: &'a HeaderMap,
    /// The headers that are lists, if they have several lines.
    joined: Vec<(&'static str, String)>,
}

impl<'a> Headers<'a> {
    fn new(headers: &'a HeaderMap) -> Self {
        let join = |name| {
            let lines: Vec<&str> = headers
                .get_all(name)
                .iter()
                .filter_map(|line| line.to_str().ok())
                .collect();
            (lines.len() > 1).then(|| (name, lines.join(",")))
        };
        Self {
            headers,
            joined: ["baggage", TRACESTATE]
                .into_iter()
                .filter_map(join)
                .collect(),
        }
    }
}

impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        match self.joined.iter().find(|(name, _)| *name == key) {
            Some((_, value)) => Some(value),
            None => self.headers.get(key)?.to_str().ok(),
        }
    }

    fn keys(&self) -> Vec<&str> {
        self.headers.keys().map(HeaderName::as_str).collect()
    }
}

struct HeadersMut<'a>(&'a mut HeaderMap);

impl Injector for HeadersMut<'_> {
    fn set(&mut self, key: &str, value: String) {
        // Go does not send an empty trace state.
        if key == TRACESTATE && value.is_empty() {
            return;
        }
        if let (Ok(key), Ok(value)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            self.0.insert(key, value);
        }
    }
}

/// Go `trace.TraceIDFromHex` and `trace.SpanIDFromHex` accept only lower-case
/// digits and no zero ids.
fn is_lower_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn trace_id(hex: &str) -> Option<TraceId> {
    let id = TraceId::from_hex(hex).ok()?;
    (hex.len() == 32 && is_lower_hex(hex) && id != TraceId::INVALID).then_some(id)
}

fn span_id(hex: &str) -> Option<SpanId> {
    let id = SpanId::from_hex(hex).ok()?;
    (hex.len() == 16 && is_lower_hex(hex) && id != SpanId::INVALID).then_some(id)
}

fn with_remote(cx: &Context, trace_id: TraceId, span_id: SpanId, sampled: bool) -> Context {
    let flags = if sampled {
        TraceFlags::SAMPLED
    } else {
        TraceFlags::default()
    };
    cx.with_remote_span_context(SpanContext::new(
        trace_id,
        span_id,
        flags,
        true,
        TraceState::default(),
    ))
}

/// Go `propagation.TraceContext`. The one of the SDK does not check the lengths
/// of the ids and loses the flag for random trace ids.
#[derive(Debug)]
struct TraceContext;

impl TraceContext {
    /// Sampled and random, the only ones that the specification has.
    const FLAGS: TraceFlags = TraceFlags::new(0x03);

    fn parse(header: &str) -> Option<(TraceId, SpanId, TraceFlags)> {
        let byte = |hex: &str| {
            let valid = hex.len() == 2 && is_lower_hex(hex);
            valid.then(|| u8::from_str_radix(hex, 16).ok()).flatten()
        };

        let mut parts = header.splitn(5, '-');
        let version = byte(parts.next()?)?;
        let trace_id = trace_id(parts.next()?)?;
        let span_id = span_id(parts.next()?)?;
        let flags = byte(parts.next()?)?;
        let rest = parts.next().unwrap_or("");

        let is_valid = match version {
            0 => rest.is_empty() && flags <= Self::FLAGS.to_u8(),
            0xff => false,
            _ => true,
        };
        is_valid.then_some((trace_id, span_id, TraceFlags::new(flags) & Self::FLAGS))
    }
}

impl TextMapPropagator for TraceContext {
    fn inject_context(&self, cx: &Context, injector: &mut dyn Injector) {
        let span = cx.span();
        let sc = span.span_context();
        if !sc.is_valid() {
            return;
        }

        injector.set(TRACESTATE, sc.trace_state().header());
        let flags = sc.trace_flags() & Self::FLAGS;
        injector.set(
            TRACEPARENT,
            format!("00-{}-{}-{flags:02x}", sc.trace_id(), sc.span_id()),
        );
    }

    fn extract_with_context(&self, cx: &Context, extractor: &dyn Extractor) -> Context {
        let Some((trace_id, span_id, flags)) = extractor.get(TRACEPARENT).and_then(Self::parse)
        else {
            return cx.clone();
        };
        let state = extractor.get(TRACESTATE).unwrap_or("");
        let state = TraceState::from_str(state).unwrap_or_default();
        cx.with_remote_span_context(SpanContext::new(trace_id, span_id, flags, true, state))
    }

    fn fields(&self) -> FieldIter<'_> {
        static FIELDS: LazyLock<[String; 2]> =
            LazyLock::new(|| [TRACEPARENT, TRACESTATE].map(str::to_owned));
        FieldIter::new(FIELDS.as_ref())
    }
}

const B3_SINGLE_HEADER: &str = "b3";
const B3_TRACE_ID: &str = "x-b3-traceid";
const B3_SPAN_ID: &str = "x-b3-spanid";
const B3_PARENT_SPAN_ID: &str = "x-b3-parentspanid";
const B3_SAMPLED: &str = "x-b3-sampled";
const B3_FLAGS: &str = "x-b3-flags";

/// Extracts both encodings, injects one of them.
#[derive(Debug)]
struct B3 {
    multi: bool,
}

/// What B3 has in addition to the flags of the span context.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct B3State {
    debug: bool,
    /// The caller left the decision about sampling to us.
    deferred: bool,
}

type B3Ids = (TraceId, SpanId, bool);

impl TextMapPropagator for B3 {
    fn inject_context(&self, cx: &Context, injector: &mut dyn Injector) {
        let span = cx.span();
        let sc = span.span_context();
        if !sc.is_valid() {
            return;
        }

        let state = cx.get::<B3State>().copied().unwrap_or_default();
        let sampled = if sc.is_sampled() { "1" } else { "0" };

        if self.multi {
            injector.set(B3_TRACE_ID, sc.trace_id().to_string());
            injector.set(B3_SPAN_ID, sc.span_id().to_string());
            if state.debug {
                injector.set(B3_FLAGS, "1".to_owned());
            } else if !state.deferred {
                injector.set(B3_SAMPLED, sampled.to_owned());
            }
        } else {
            let mut value = format!("{}-{}", sc.trace_id(), sc.span_id());
            if state.debug {
                value.push_str("-d");
            } else if !state.deferred {
                value.push('-');
                value.push_str(sampled);
            }
            injector.set(B3_SINGLE_HEADER, value);
        }
    }

    fn extract_with_context(&self, cx: &Context, extractor: &dyn Extractor) -> Context {
        let mut state = B3State::default();
        let ids = extractor
            .get(B3_SINGLE_HEADER)
            .and_then(|header| extract_b3_single(&mut state, header))
            .or_else(|| extract_b3_multi(&mut state, extractor));

        match ids {
            Some((trace_id, span_id, sampled)) => {
                with_remote(cx, trace_id, span_id, sampled).with_value(state)
            }
            None => {
                state.deferred = false;
                cx.with_value(state)
            }
        }
    }

    fn fields(&self) -> FieldIter<'_> {
        static SINGLE: LazyLock<[String; 1]> =
            LazyLock::new(|| [B3_SINGLE_HEADER].map(str::to_owned));
        static MULTI: LazyLock<[String; 4]> =
            LazyLock::new(|| [B3_TRACE_ID, B3_SPAN_ID, B3_SAMPLED, B3_FLAGS].map(str::to_owned));
        FieldIter::new(if self.multi {
            MULTI.as_ref()
        } else {
            SINGLE.as_ref()
        })
    }
}

/// `{trace id}-{span id}[-{sampling}[-{parent span id}]]` or `{sampling}`,
/// which only has an effect on the state.
fn extract_b3_single(state: &mut B3State, header: &str) -> Option<B3Ids> {
    let parts: Vec<&str> = header.split('-').collect();
    let (ids, sampling) = match parts[..] {
        [sampling] if sampling.len() == 1 => (None, sampling),
        [trace, span] => (Some((trace, span)), ""),
        [trace, span, sampling] if sampling.len() == 1 => (Some((trace, span)), sampling),
        [trace, span, sampling, parent] if sampling.len() == 1 => {
            span_id(parent)?;
            (Some((trace, span)), sampling)
        }
        _ => return None,
    };
    let ids = match ids {
        Some((trace, span)) => Some((trace_id(&pad_trace_id(trace))?, span_id(span)?)),
        None => None,
    };

    let sampled = match sampling {
        "" => {
            state.deferred = true;
            false
        }
        "d" => {
            state.debug = true;
            true
        }
        "1" => true,
        "0" => false,
        _ => return None,
    };

    let (trace_id, span_id) = ids?;
    Some((trace_id, span_id, sampled))
}

fn extract_b3_multi(state: &mut B3State, extractor: &dyn Extractor) -> Option<B3Ids> {
    let get = |key| extractor.get(key).unwrap_or("");

    let has_sampled = !get(B3_SAMPLED).is_empty();
    let mut sampled = match get(B3_SAMPLED).to_lowercase().as_str() {
        "" | "0" | "false" => false,
        "1" | "true" => true,
        _ => return None,
    };
    state.deferred = !has_sampled;

    let debug = get(B3_FLAGS) == "1";
    if debug {
        *state = B3State {
            debug: true,
            deferred: false,
        };
        sampled = true;
    }

    let trace_id = trace_id(&pad_trace_id(get(B3_TRACE_ID)))?;
    let span = span_id(get(B3_SPAN_ID))?;
    let parent = get(B3_PARENT_SPAN_ID);
    if !parent.is_empty() {
        span_id(parent)?;
    }

    state.debug = debug;
    Some((trace_id, span, sampled))
}

/// Accepts ids of 64 bits.
fn pad_trace_id(id: &str) -> String {
    if id.len() == 16 {
        format!("{id:0>32}")
    } else {
        id.to_owned()
    }
}

const JAEGER_FIELDS: [&str; 1] = ["uber-trace-id"];

#[derive(Debug)]
struct Jaeger;

/// Marks the context of a trace with the debug flag.
struct JaegerDebug;

impl TextMapPropagator for Jaeger {
    fn inject_context(&self, cx: &Context, injector: &mut dyn Injector) {
        let span = cx.span();
        let sc = span.span_context();
        if !sc.is_valid() {
            return;
        }

        let flags = if cx.get::<JaegerDebug>().is_some() {
            3
        } else {
            u8::from(sc.is_sampled())
        };
        injector.set(
            JAEGER_FIELDS[0],
            format!("{}:{}:0:{flags}", sc.trace_id(), sc.span_id()),
        );
    }

    fn extract_with_context(&self, cx: &Context, extractor: &dyn Extractor) -> Context {
        let Some((trace_id, span_id, flags)) =
            extractor.get(JAEGER_FIELDS[0]).and_then(parse_jaeger)
        else {
            return cx.clone();
        };

        let sampled = flags & 1 != 0;
        let mut cx = with_remote(cx, trace_id, span_id, sampled);
        if sampled && flags & 2 != 0 {
            cx = cx.with_value(JaegerDebug);
        }
        cx
    }

    fn fields(&self) -> FieldIter<'_> {
        static FIELDS: LazyLock<[String; 1]> = LazyLock::new(|| JAEGER_FIELDS.map(str::to_owned));
        FieldIter::new(FIELDS.as_ref())
    }
}

fn parse_jaeger(header: &str) -> Option<(TraceId, SpanId, i64)> {
    let parts: Vec<&str> = header.split(':').collect();
    let [trace, span, _, flags] = parts[..] else {
        return None;
    };
    let flags = if flags.is_empty() {
        0
    } else {
        i64::from_str_radix(flags, 16).ok()?
    };
    Some((
        trace_id(&format!("{trace:0>32}"))?,
        span_id(&format!("{span:0>16}"))?,
        flags,
    ))
}

const OT_FIELDS: [&str; 3] = ["ot-tracer-traceid", "ot-tracer-spanid", "ot-tracer-sampled"];
const OT_BAGGAGE_PREFIX: &str = "ot-baggage-";

#[derive(Debug)]
struct OtTrace;

impl TextMapPropagator for OtTrace {
    fn inject_context(&self, cx: &Context, injector: &mut dyn Injector) {
        let span = cx.span();
        let sc = span.span_context();
        if !sc.is_valid() {
            return;
        }

        injector.set(OT_FIELDS[0], sc.trace_id().to_string()[16..].to_owned());
        injector.set(OT_FIELDS[1], sc.span_id().to_string());
        injector.set(OT_FIELDS[2], sc.is_sampled().to_string());
        for (key, (value, _)) in cx.baggage() {
            injector.set(&format!("{OT_BAGGAGE_PREFIX}{key}"), value.to_string());
        }
    }

    fn extract_with_context(&self, cx: &Context, extractor: &dyn Extractor) -> Context {
        let get = |key| extractor.get(key).unwrap_or("");

        let sampled = match get(OT_FIELDS[2]).to_lowercase().as_str() {
            "1" | "true" => true,
            "" | "0" | "false" => false,
            _ => return cx.clone(),
        };
        let trace = pad_trace_id(get(OT_FIELDS[0]));
        let (Some(trace_id), Some(span_id)) = (trace_id(&trace), span_id(get(OT_FIELDS[1]))) else {
            return cx.clone();
        };

        let baggage: Baggage = extractor
            .keys()
            .into_iter()
            .filter_map(|header| {
                // Header names are in lower case here.
                let key = header.strip_prefix(OT_BAGGAGE_PREFIX)?;
                Some(KeyValueMetadata::new(
                    Key::from(key.to_owned()),
                    StringValue::from(extractor.get(header)?.to_owned()),
                    "",
                ))
            })
            .collect();

        let mut cx = with_remote(cx, trace_id, span_id, sampled);
        if !baggage.is_empty() {
            cx = cx.with_baggage(baggage);
        }
        cx
    }

    fn fields(&self) -> FieldIter<'_> {
        static FIELDS: LazyLock<[String; 3]> = LazyLock::new(|| OT_FIELDS.map(str::to_owned));
        FieldIter::new(FIELDS.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn propagator(names: &[&str]) -> Result<Propagator> {
        Propagator::new(&names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn unknown_names() {
        let err = propagator(&["b3", "x", "b3", "y"]).unwrap_err();
        assert_eq!(err.to_string(), "unknown propagator: x,y");
        assert!(propagator(&["x", "none"]).unwrap().0.is_empty());
        assert_eq!(propagator(&["b3", "b3"]).unwrap().0.len(), 1);
    }

    #[test]
    fn jaeger_rejects_malformed_headers() {
        for header in [
            "",
            "1:2:3",
            "1:2:3:4:5",
            "0:2:0:1",
            "1:0:0:1",
            "AB:2:0:1",
            "1:2:0:x",
        ] {
            assert!(parse_jaeger(header).is_none(), "{header}");
        }
    }
}
