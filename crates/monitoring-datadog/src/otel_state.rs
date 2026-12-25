//! The `ot` member of the W3C tracestate: the sampling probability in the form
//! of OpenTelemetry.

use std::fmt::Write;

use crate::sampler::{KNUTH_FACTOR, sampled_by_rate};

const HEX_LEN: usize = 14;
/// 2^56
const RANGE: u64 = 1 << 56;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct OtelState {
    /// The random value.
    rv: Option<u64>,
    /// The threshold: a trace with `rv` below it is dropped.
    th: Option<u64>,
    /// The other members.
    unknown: String,
    /// Whether `rv` or `th` is of the incoming request.
    upstream: bool,
}

pub(crate) fn is_lower_hex(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl OtelState {
    pub(crate) fn parse(value: &str) -> Self {
        let mut state = Self::default();
        for member in value.split(';') {
            let Some((key, v)) = member.split_once(':') else {
                continue;
            };
            match key {
                "rv" => {
                    if v.len() == HEX_LEN && is_lower_hex(v) {
                        state.rv = u64::from_str_radix(v, 16).ok();
                    }
                }
                "th" => {
                    if v.len() <= HEX_LEN && is_lower_hex(v) {
                        state.th = u64::from_str_radix(&format!("{v:0<HEX_LEN$}"), 16).ok();
                    }
                }
                _ => {
                    if !state.unknown.is_empty() {
                        state.unknown.push(';');
                    }
                    state.unknown.push_str(member);
                }
            }
        }
        state.upstream = state.has_decision();
        state
    }

    pub(crate) fn has_decision(&self) -> bool {
        self.rv.is_some() || self.th.is_some()
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.has_decision() && self.unknown.is_empty()
    }

    pub(crate) fn set_probability(&mut self, trace_id: u64, rate: f64) {
        if rate <= 0.0 {
            self.clear_probability();
            return;
        }
        if self.upstream {
            return;
        }

        let mut rv = !trace_id.wrapping_mul(KNUTH_FACTOR) >> 8;
        let th = (((1.0 - rate) * RANGE as f64).round() as u64).min(RANGE - 1);
        // The two values must give the decision that was really made.
        if sampled_by_rate(trace_id, rate) {
            rv = rv.max(th);
        } else if th > 0 && rv >= th {
            rv = th - 1;
        }
        self.rv = Some(rv);
        self.th = Some(th);
    }

    pub(crate) fn clear_probability(&mut self) {
        if !self.upstream {
            self.rv = None;
            self.th = None;
        }
    }

    pub(crate) fn write(&self, out: &mut String) {
        let start = out.len();
        let separator = |out: &mut String| {
            if out.len() > start {
                out.push(';');
            }
        };
        if let Some(rv) = self.rv {
            let _ = write!(out, "rv:{rv:0HEX_LEN$x}");
        }
        if let Some(th) = self.th {
            separator(out);
            let th = format!("{th:0HEX_LEN$x}");
            let digits = th.trim_end_matches('0');
            out.push_str("th:");
            out.push_str(if digits.is_empty() { "0" } else { digits });
        }
        if !self.unknown.is_empty() {
            separator(out);
            out.push_str(&self.unknown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(state: &OtelState) -> String {
        let mut text = String::new();
        state.write(&mut text);
        text
    }

    #[test]
    fn sets_probability() {
        let mut state = OtelState::default();
        // The values of `testdata/rates.json`.
        state.set_probability(3_365_986_154_925_605_389, 0.5);
        assert_eq!(text(&state), "rv:ad1d793caf61ea;th:8");
        state.set_probability(3_365_986_154_925_605_389, 1.0);
        assert_eq!(text(&state), "rv:ad1d793caf61ea;th:0");
        state.set_probability(3_365_986_154_925_605_389, 0.0);
        assert!(state.is_empty());
    }

    #[test]
    fn keeps_upstream_decision() {
        let mut state = OtelState::parse("x:y;th:8;bad;rv:0123456789ABCD");
        state.set_probability(1, 0.25);
        state.clear_probability();
        assert_eq!(text(&state), "th:8;x:y");
    }
}
