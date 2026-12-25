use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::span::SpanData;
use crate::trace::{SamplerName, Trace};

pub(crate) const KNUTH_FACTOR: u64 = 1_111_111_111_111_111_111;

const PRIORITY_USER_REJECT: i64 = -1;
const PRIORITY_AUTO_REJECT: i64 = 0;
pub(crate) const PRIORITY_AUTO_KEEP: i64 = 1;
const PRIORITY_USER_KEEP: i64 = 2;

const AGENT_RATE: &str = "_dd.agent_psr";
const RULE_RATE: &str = "_dd.rule_psr";
const LIMITER_RATE: &str = "_dd.limit_psr";
const KNUTH_RATE: &str = "_dd.p.ksr";

pub(crate) fn sampled_by_rate(trace_id: u64, rate: f64) -> bool {
    if rate == 1.0 {
        true
    } else if rate == 0.0 {
        false
    } else {
        trace_id.wrapping_mul(KNUTH_FACTOR) <= (rate * u64::MAX as f64) as u64
    }
}

fn format_rate(rate: f64) -> String {
    let s = format!("{rate:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(crate) struct Sampler {
    /// The rate of `DD_TRACE_SAMPLE_RATE`.
    global: Option<(f64, Mutex<RateLimiter>)>,
    agent: Mutex<AgentRates>,
}

impl Sampler {
    pub(crate) fn new(sample_rate: Option<f64>, rate_limit: f64) -> Self {
        Self {
            global: sample_rate.map(|rate| (rate, Mutex::new(RateLimiter::new(rate_limit)))),
            agent: Mutex::new(AgentRates::default()),
        }
    }

    pub(crate) fn sample(&self, span: &mut SpanData, trace: &mut Trace) {
        match &self.global {
            Some((rate, limiter)) => {
                let limiter = &mut limiter.lock().unwrap_or_else(PoisonError::into_inner);
                sample_by_rule(*rate, limiter, span, trace);
            }
            None => {
                let agent = self.agent.lock().unwrap_or_else(PoisonError::into_inner);
                agent.sample(span, trace);
            }
        }
    }

    /// Takes the rates of an answer of the agent.
    pub(crate) fn update(&self, rates: HashMap<String, f64>) {
        self.agent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update(rates, Instant::now());
    }
}

fn sample_by_rule(rate: f64, limiter: &mut RateLimiter, span: &mut SpanData, trace: &mut Trace) {
    span.set_metric(RULE_RATE, rate);
    span.set_meta(KNUTH_RATE, format_rate(rate));

    if !sampled_by_rate(span.trace_id, rate) {
        trace.set_priority(PRIORITY_USER_REJECT, SamplerName::RuleRate);
        trace.otel.set_probability(span.trace_id, rate);
        return;
    }

    let (allowed, effective_rate) = limiter.allow_one(Instant::now());
    if allowed {
        trace.set_priority(PRIORITY_USER_KEEP, SamplerName::RuleRate);
        trace.otel.set_probability(span.trace_id, rate);
    } else {
        trace.set_priority(PRIORITY_USER_REJECT, SamplerName::RuleRate);
        trace.otel.clear_probability();
    }
    span.set_metric(LIMITER_RATE, effective_rate);
}

/// A token bucket for the traces of a second.
struct RateLimiter {
    limit: f64,
    tokens: f64,
    refilled: Instant,

    /// The start of the current second.
    second: Instant,
    allowed: f64,
    seen: f64,
    prev_allowed: f64,
    prev_seen: f64,
}

impl RateLimiter {
    fn new(limit: f64) -> Self {
        let now = Instant::now();
        Self {
            limit,
            tokens: limit.ceil(),
            refilled: now,
            second: now,
            allowed: 0.0,
            seen: 0.0,
            prev_allowed: 0.0,
            prev_seen: 0.0,
        }
    }

    /// Returns the decision and the effective rate.
    fn allow_one(&mut self, now: Instant) -> (bool, f64) {
        let since = now.saturating_duration_since(self.second);
        if since.as_secs() >= 1 {
            (self.prev_allowed, self.prev_seen) = if since.as_secs() == 1 && self.seen > 0.0 {
                (self.allowed, self.seen)
            } else {
                (0.0, 0.0)
            };
            self.second = now;
            self.allowed = 0.0;
            self.seen = 0.0;
        }

        let elapsed = now.saturating_duration_since(self.refilled).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.limit).min(self.limit.ceil());
        self.refilled = now;

        self.seen += 1.0;
        let allowed = self.tokens >= 1.0;
        if allowed {
            self.tokens -= 1.0;
            self.allowed += 1.0;
        }

        let rate = (self.prev_allowed + self.allowed) / (self.prev_seen + self.seen);
        (allowed, rate)
    }
}

/// The rates that the agent asks for.
struct AgentRates {
    /// By the service and the environment.
    rates: HashMap<(String, String), f64>,
    default: f64,
    loaded: bool,
    last_capped: Option<Instant>,
}

impl Default for AgentRates {
    fn default() -> Self {
        Self {
            rates: HashMap::new(),
            default: 1.0,
            loaded: false,
            last_capped: None,
        }
    }
}

impl AgentRates {
    fn sample(&self, span: &mut SpanData, trace: &mut Trace) {
        let env = span.meta.get("env").cloned().unwrap_or_default();
        let key = (span.service.clone(), env);
        let rate = self.rates.get(&key).copied().unwrap_or(self.default);

        let priority = if sampled_by_rate(span.trace_id, rate) {
            PRIORITY_AUTO_KEEP
        } else {
            PRIORITY_AUTO_REJECT
        };
        trace.set_priority(priority, SamplerName::AgentRate);
        span.set_metric(AGENT_RATE, rate);
        if self.loaded {
            span.set_meta(KNUTH_RATE, format_rate(rate));
            trace.otel.set_probability(span.trace_id, rate);
        }
    }

    /// A rate grows at most twice in a second.
    fn update(&mut self, rates: HashMap<String, f64>, now: Instant) {
        self.loaded = true;
        let can_increase = self
            .last_capped
            .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(1));

        let mut capped = false;
        let rates = rates
            .into_iter()
            .map(|(key, new)| {
                let key = parse_key(&key);
                let old = self.rates.get(&key).copied().unwrap_or(self.default);
                let rate = if new <= old || old == 0.0 {
                    new
                } else if can_increase {
                    capped = true;
                    new.min(old * 2.0)
                } else {
                    old
                };
                (key, rate)
            })
            .collect();

        if capped {
            self.last_capped = Some(now);
        }
        self.rates = rates;
        if let Some(rate) = self.rates.remove(&Default::default()) {
            self.default = rate;
        }
    }
}

/// Parses `service:NAME,env:NAME`.
fn parse_key(key: &str) -> (String, String) {
    key.strip_prefix("service:")
        .and_then(|key| key.split_once(",env:"))
        .map(|(service, env)| (service.to_owned(), env.to_owned()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_rates() {
        for (rate, want) in [
            (1.0, "1"),
            (0.0, "0"),
            (0.5, "0.5"),
            (0.1234567, "0.123457"),
            (0.00000001, "0"),
        ] {
            assert_eq!(format_rate(rate), want);
        }
    }

    #[test]
    fn limits_rate() {
        let mut limiter = RateLimiter::new(1.5);
        let start = limiter.second;
        let at = |ms: u64| start + Duration::from_millis(ms);

        assert_eq!(limiter.allow_one(at(0)), (true, 1.0));
        assert_eq!(limiter.allow_one(at(0)), (true, 1.0));
        assert_eq!(limiter.allow_one(at(100)), (false, 2.0 / 3.0));
        // A new second counts with the previous one.
        assert_eq!(limiter.allow_one(at(1000)), (true, 0.75));
        // After a pause it does not.
        assert_eq!(limiter.allow_one(at(3000)), (true, 1.0));
    }

    #[test]
    fn ramps_up_agent_rates() {
        let mut agent = AgentRates::default();
        let start = Instant::now();
        let mut update = |ms: u64, rate: f64| {
            let rates = HashMap::from([
                ("service:,env:".to_owned(), rate),
                ("service:a,env:b".to_owned(), rate),
            ]);
            agent.update(rates, start + Duration::from_millis(ms));
            let key = ("a".to_owned(), "b".to_owned());
            assert_eq!(agent.rates, HashMap::from([(key, agent.default)]));
            agent.default
        };

        assert_eq!(update(0, 0.1), 0.1);
        assert_eq!(update(0, 1.0), 0.2);
        assert_eq!(update(500, 1.0), 0.2);
        assert_eq!(update(1000, 1.0), 0.4);
        assert_eq!(update(1500, 0.0), 0.0);
        assert_eq!(update(1500, 1.0), 1.0);
    }
}
