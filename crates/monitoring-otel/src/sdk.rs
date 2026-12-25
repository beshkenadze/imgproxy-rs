//! What the Go SDK reads from the environment: batches, limits, the sampler.
//!
//! The Rust SDK reads some of these variables, too, but from the environment of
//! the process and with other rules, so it always gets explicit values.

use std::time::Duration;

use imgproxy_env::Env;
use opentelemetry_sdk::metrics::Temporality;
use opentelemetry_sdk::trace::{Sampler, SpanLimits};
use opentelemetry_sdk::{logs, trace};

use crate::warn;

fn var<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name).filter(|v| !v.is_empty())
}

fn int(env: &Env, name: &str) -> Option<i64> {
    let value = var(env, name)?;
    value
        .parse()
        .map_err(|_| warn(format!("invalid value for {name}: invalid integer")))
        .ok()
}

fn positive(env: &Env, name: &str) -> Option<usize> {
    int(env, name)
        .filter(|n| *n > 0)
        .and_then(|n| usize::try_from(n).ok())
}

fn millis(env: &Env, name: &str) -> Option<Duration> {
    positive(env, name).map(|n| Duration::from_millis(n as u64))
}

pub(crate) fn span_batch_config(env: &Env) -> trace::BatchConfig {
    const DEFAULT_SIZE: usize = 512;

    let queue = positive(env, "OTEL_BSP_MAX_QUEUE_SIZE").unwrap_or(2048);
    let mut size = positive(env, "OTEL_BSP_MAX_EXPORT_BATCH_SIZE").unwrap_or(DEFAULT_SIZE);
    if size > queue {
        size = DEFAULT_SIZE.min(queue);
    }

    trace::BatchConfigBuilder::default()
        .with_max_queue_size(queue)
        .with_max_export_batch_size(size)
        .with_scheduled_delay(
            millis(env, "OTEL_BSP_SCHEDULE_DELAY").unwrap_or(Duration::from_secs(5)),
        )
        .build()
}

pub(crate) fn log_batch_config(env: &Env) -> logs::BatchConfig {
    let queue = positive(env, "OTEL_BLRP_MAX_QUEUE_SIZE").unwrap_or(2048);
    let size = positive(env, "OTEL_BLRP_MAX_EXPORT_BATCH_SIZE")
        .unwrap_or(512)
        .min(queue);

    logs::BatchConfigBuilder::default()
        .with_max_queue_size(queue)
        .with_max_export_batch_size(size)
        .with_scheduled_delay(
            millis(env, "OTEL_BLRP_SCHEDULE_DELAY").unwrap_or(Duration::from_secs(1)),
        )
        .build()
}

/// The limits that the SDK does not have.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AttributeLimits {
    /// The maximum number of characters in a string.
    pub value_length: Option<usize>,
    pub count: Option<usize>,
}

impl AttributeLimits {
    pub fn truncate(&self, value: &mut String) {
        if let Some((end, _)) = self
            .value_length
            .and_then(|limit| value.char_indices().nth(limit))
        {
            value.truncate(end);
        }
    }
}

/// A negative limit means no limit.
fn limit(value: i64) -> Option<usize> {
    usize::try_from(value).ok()
}

/// The first variable that is set counts, even if its value is not valid.
fn first_limit(env: &Env, names: [&str; 2], default: i64) -> i64 {
    names
        .iter()
        .find(|name| var(env, name).is_some())
        .and_then(|name| int(env, name))
        .unwrap_or(default)
}

pub(crate) fn span_limits(env: &Env) -> (SpanLimits, AttributeLimits) {
    let sdk = |value: i64| u32::try_from(value).unwrap_or(u32::MAX);
    let get = |name| sdk(int(env, name).unwrap_or(128));

    let count = first_limit(
        env,
        [
            "OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT",
            "OTEL_ATTRIBUTE_COUNT_LIMIT",
        ],
        128,
    );
    let length = first_limit(
        env,
        [
            "OTEL_SPAN_ATTRIBUTE_VALUE_LENGTH_LIMIT",
            "OTEL_ATTRIBUTE_VALUE_LENGTH_LIMIT",
        ],
        -1,
    );

    (
        SpanLimits {
            max_events_per_span: get("OTEL_SPAN_EVENT_COUNT_LIMIT"),
            max_attributes_per_span: sdk(count),
            max_links_per_span: get("OTEL_SPAN_LINK_COUNT_LIMIT"),
            max_attributes_per_event: get("OTEL_EVENT_ATTRIBUTE_COUNT_LIMIT"),
            max_attributes_per_link: get("OTEL_LINK_ATTRIBUTE_COUNT_LIMIT"),
        },
        AttributeLimits {
            value_length: limit(length),
            count: limit(count),
        },
    )
}

pub(crate) fn log_limits(env: &Env) -> AttributeLimits {
    AttributeLimits {
        value_length: int(env, "OTEL_LOGRECORD_ATTRIBUTE_VALUE_LENGTH_LIMIT").and_then(limit),
        count: limit(int(env, "OTEL_LOGRECORD_ATTRIBUTE_COUNT_LIMIT").unwrap_or(128)),
    }
}

pub(crate) fn sampler(env: &Env) -> Sampler {
    let parent_based = |root| Sampler::ParentBased(Box::new(root));

    let name = env.get("OTEL_TRACES_SAMPLER").unwrap_or("").trim();
    match name.to_lowercase().as_str() {
        "" => parent_based(Sampler::AlwaysOn),
        "always_on" => Sampler::AlwaysOn,
        "always_off" => Sampler::AlwaysOff,
        "traceidratio" => ratio(env),
        "parentbased_always_on" => parent_based(Sampler::AlwaysOn),
        "parentbased_always_off" => parent_based(Sampler::AlwaysOff),
        "parentbased_traceidratio" => parent_based(ratio(env)),
        _ => {
            warn("unsupported sampler");
            parent_based(Sampler::AlwaysOn)
        }
    }
}

fn ratio(env: &Env) -> Sampler {
    let arg = env.get("OTEL_TRACES_SAMPLER_ARG").unwrap_or("").trim();
    if arg.is_empty() {
        return Sampler::TraceIdRatioBased(1.0);
    }

    let error = match arg.parse::<f64>() {
        Err(_) => "parsing sampler argument: invalid number",
        Ok(v) if v < 0.0 => "invalid trace ID ratio: less than 0.0",
        Ok(v) if v > 1.0 => "invalid trace ID ratio: greater than 1.0",
        Ok(v) => return Sampler::TraceIdRatioBased(v),
    };
    warn(error);
    Sampler::TraceIdRatioBased(1.0)
}

pub(crate) fn temporality(env: &Env) -> Temporality {
    const NAME: &str = "OTEL_EXPORTER_OTLP_METRICS_TEMPORALITY_PREFERENCE";
    match env.get(NAME).unwrap_or("").trim().to_lowercase().as_str() {
        "" | "cumulative" => Temporality::Cumulative,
        "delta" => Temporality::Delta,
        "lowmemory" => Temporality::LowMemory,
        _ => {
            warn(format!("{NAME} is set to an invalid value, ignoring."));
            Temporality::Cumulative
        }
    }
}

pub(crate) fn exponential_histograms(env: &Env) -> bool {
    const NAME: &str = "OTEL_EXPORTER_OTLP_METRICS_DEFAULT_HISTOGRAM_AGGREGATION";
    match env.get(NAME).unwrap_or("").trim().to_lowercase().as_str() {
        "" | "explicit_bucket_histogram" => false,
        "base2_exponential_bucket_histogram" => true,
        _ => {
            warn(format!("{NAME} is set to an invalid value, ignoring."));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samplers() {
        for (name, arg, want) in [
            ("", "", "ParentBased(AlwaysOn)"),
            (" ALWAYS_OFF ", "", "AlwaysOff"),
            ("traceidratio", "0.25", "TraceIdRatioBased(0.25)"),
            ("traceidratio", "2", "TraceIdRatioBased(1.0)"),
            (
                "parentbased_traceidratio",
                "x",
                "ParentBased(TraceIdRatioBased(1.0))",
            ),
            ("jaeger_remote", "", "ParentBased(AlwaysOn)"),
        ] {
            let env = Env::from_pairs([
                ("OTEL_TRACES_SAMPLER", name),
                ("OTEL_TRACES_SAMPLER_ARG", arg),
            ]);
            assert_eq!(format!("{:?}", sampler(&env)), want, "{name}");
        }
    }

    #[test]
    fn limits() {
        let (sdk, attrs) = span_limits(&Env::default());
        assert_eq!(sdk.max_attributes_per_span, 128);
        assert_eq!((attrs.count, attrs.value_length), (Some(128), None));

        let (sdk, attrs) = span_limits(&Env::from_pairs([
            ("OTEL_ATTRIBUTE_COUNT_LIMIT", "-1"),
            ("OTEL_SPAN_ATTRIBUTE_VALUE_LENGTH_LIMIT", "2"),
            ("OTEL_ATTRIBUTE_VALUE_LENGTH_LIMIT", "5"),
        ]));
        assert_eq!(sdk.max_attributes_per_span, u32::MAX);
        assert_eq!(attrs.count, None);
        let mut value = "ёжик".to_owned();
        attrs.truncate(&mut value);
        assert_eq!(value, "ёж");
    }
}
