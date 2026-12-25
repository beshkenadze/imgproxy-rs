use std::collections::BTreeMap;

use crate::otel_state::OtelState;
use crate::span::SpanData;

/// The tag of the reason of a sampling decision.
pub(crate) const DECISION_MAKER: &str = "_dd.p.dm";
/// The tag of the upper 64 bits of a trace ID.
pub(crate) const TRACE_ID_128: &str = "_dd.p.tid";
/// The tracestate of the incoming request is kept as a propagating tag.
pub(crate) const TRACESTATE: &str = "tracestate";

/// Who made a sampling decision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SamplerName {
    Unknown,
    Default,
    AgentRate,
    RuleRate,
}

impl SamplerName {
    fn decision_maker(self) -> Option<&'static str> {
        match self {
            Self::Unknown => None,
            Self::Default => Some("-0"),
            Self::AgentRate => Some("-1"),
            Self::RuleRate => Some("-3"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TraceId {
    pub(crate) upper: u64,
    pub(crate) lower: u64,
}

impl TraceId {
    pub(crate) fn is_empty(self) -> bool {
        self == Self::default()
    }

    pub(crate) fn hex(self) -> String {
        format!("{:016x}{:016x}", self.upper, self.lower)
    }
}

/// The spans that go to the agent together, none of them is `None` then.
pub(crate) type Chunk = Vec<Option<SpanData>>;

/// What the spans of a trace share.
#[derive(Default)]
pub(crate) struct Trace {
    /// The ID of the local root span.
    pub(crate) root: Option<u64>,
    /// The spans since the last chunk, in the order of their starts.
    spans: Chunk,
    /// How many of them have ended.
    finished: usize,
    pub(crate) tags: BTreeMap<String, String>,
    /// The tags that go to other services.
    pub(crate) propagating: BTreeMap<String, String>,
    priority: Option<i64>,
    /// Whether the priority is final.
    pub(crate) locked: bool,
    pub(crate) otel: OtelState,
}

impl Trace {
    pub(crate) fn priority(&self) -> Option<i64> {
        self.priority
    }

    /// Does nothing if the priority is final.
    pub(crate) fn set_priority(&mut self, priority: i64, sampler: SamplerName) {
        if self.locked {
            return;
        }
        self.priority = Some(priority);
        if priority <= 0 {
            self.propagating.remove(DECISION_MAKER);
        } else if let Some(dm) = sampler.decision_maker() {
            self.set_propagating(DECISION_MAKER, dm);
        }
    }

    pub(crate) fn set_propagating(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.propagating.insert(key.into(), value.into());
    }

    pub(crate) fn tracestate(&self) -> &str {
        self.propagating.get(TRACESTATE).map_or("", String::as_str)
    }

    /// Keeps [`TRACE_ID_128`] equal to the trace ID.
    pub(crate) fn sync_trace_id(&mut self, id: TraceId) {
        if id.upper == 0 {
            self.propagating.remove(TRACE_ID_128);
        } else {
            self.set_propagating(TRACE_ID_128, format!("{:016x}", id.upper));
        }
    }

    /// Registers a started span and returns its index in the chunk.
    pub(crate) fn push(&mut self, span_id: u64) -> usize {
        self.root.get_or_insert(span_id);
        self.spans.push(None);
        self.spans.len() - 1
    }

    /// Returns the spans of a chunk when the last of them ends.
    pub(crate) fn finish(&mut self, index: usize, span: SpanData) -> Option<Chunk> {
        self.spans[index] = Some(span);
        self.finished += 1;
        if self.finished < self.spans.len() {
            return None;
        }
        self.finished = 0;
        Some(std::mem::take(&mut self.spans))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_order_of_starts() {
        let mut trace = Trace::default();
        let span = |span_id| SpanData {
            span_id,
            ..SpanData::default()
        };
        for id in 1..=3 {
            assert_eq!(trace.push(id), id as usize - 1);
        }
        let buffer = trace.spans.as_ptr();
        assert!(trace.finish(2, span(3)).is_none());
        assert!(trace.finish(0, span(1)).is_none());
        let chunk = trace.finish(1, span(2)).unwrap();

        // The spans are not copied while the trace is locked.
        assert_eq!(chunk.as_ptr(), buffer);
        let ids: Vec<_> = chunk.iter().flatten().map(|span| span.span_id).collect();
        assert_eq!(ids, [1, 2, 3]);

        assert_eq!((trace.push(4), trace.root), (0, Some(1)));
        assert_eq!(trace.finish(0, span(4)).unwrap().len(), 1);
    }
}
