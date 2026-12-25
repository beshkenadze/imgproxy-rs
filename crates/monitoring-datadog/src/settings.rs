//! The variables of `dd-trace-go`, with their OpenTelemetry counterparts.

use std::collections::BTreeMap;
use std::time::Duration;

use imgproxy_env::{self as env, Env};
use url::Url;

use crate::log::warn;
use crate::propagator::Propagator;

const MAX_TAGS_LEN: i64 = 512;

static RETRY_INTERVAL: env::Duration = env::duration("DD_TRACE_RETRY_INTERVAL");

/// The variables that turn on a feature that is not ported.
const NOT_PORTED_FLAGS: &[&str] = &[
    "DD_APPSEC_ENABLED",
    "DD_CIVISIBILITY_ENABLED",
    "DD_DATA_STREAMS_ENABLED",
    "DD_DYNAMIC_INSTRUMENTATION_ENABLED",
    "DD_LLMOBS_ENABLED",
    "DD_LOGS_OTEL_ENABLED",
    "DD_METRICS_OTEL_ENABLED",
    "DD_RUNTIME_METRICS_ENABLED",
    "DD_RUNTIME_METRICS_V2_ENABLED",
    "DD_TRACE_DEBUG",
    "DD_TRACE_DEBUG_ABANDONED_SPANS",
    "DD_TRACE_OTEL_SEMANTICS_ENABLED",
    "DD_TRACE_PARTIAL_FLUSH_ENABLED",
    "DD_TRACE_PEER_SERVICE_DEFAULTS_ENABLED",
    "DD_TRACE_STATS_COMPUTATION_ENABLED",
    "OTEL_TRACES_SPAN_METRICS_ENABLED",
];

/// The variables that configure a feature that is not ported.
const NOT_PORTED_VALUES: &[&str] = &[
    "AWS_LAMBDA_FUNCTION_NAME",
    "DD_SPAN_SAMPLING_RULES",
    "DD_SPAN_SAMPLING_RULES_FILE",
    "DD_TRACE_FEATURES",
    "DD_TRACE_LOG_DIRECTORY",
    "DD_TRACE_SAMPLING_RULES",
    "DD_TRACE_SAMPLING_RULES_FILE",
];

/// Returns the variable that selects a feature that is not ported.
pub(crate) fn not_ported(env: &Env) -> Option<&'static str> {
    let flag = |name| get(env, name).and_then(parse_bool);

    if let Some(name) = NOT_PORTED_FLAGS.iter().find(|n| flag(n) == Some(true)) {
        return Some(name);
    }
    if let Some(name) = NOT_PORTED_VALUES.iter().find(|n| get(env, n).is_some()) {
        return Some(name);
    }
    if flag("DD_APM_TRACING_ENABLED") == Some(false) {
        return Some("DD_APM_TRACING_ENABLED");
    }
    if get(env, "DD_TRACE_AGENT_PROTOCOL_VERSION") == Some("1.0") {
        return Some("DD_TRACE_AGENT_PROTOCOL_VERSION");
    }
    // An explicit protocol of the agent wins over the export by OTLP.
    if get(env, "OTEL_TRACES_EXPORTER") == Some("otlp")
        && get(env, "DD_TRACE_AGENT_PROTOCOL_VERSION").is_none()
    {
        return Some("OTEL_TRACES_EXPORTER");
    }
    None
}

pub(crate) struct Settings {
    pub(crate) env: String,
    pub(crate) hostname: Option<String>,
    pub(crate) tags: Vec<(String, String)>,
    pub(crate) git_tags: Vec<(&'static str, String)>,
    pub(crate) service_mapping: BTreeMap<String, String>,
    pub(crate) tracing_enabled: bool,
    pub(crate) trace_id_128: bool,
    pub(crate) process_tags: bool,
    pub(crate) attribute_schema: f64,
    pub(crate) sample_rate: Option<f64>,
    pub(crate) rate_limit: f64,
    pub(crate) timeout: Option<Duration>,
    pub(crate) peer_service_mapping: BTreeMap<String, String>,
    pub(crate) retries: u32,
    pub(crate) retry_interval: Duration,
    pub(crate) logging_rate: Duration,
}

impl Settings {
    pub(crate) fn new(env: &Env) -> Self {
        let flag = |name, default| get(env, name).and_then(parse_bool).unwrap_or(default);

        let dd_tags = get(env, "DD_TAGS").map(|v| pairs(v, ':'));
        let mut tags = dd_tags.clone().unwrap_or_else(|| {
            get(env, "OTEL_RESOURCE_ATTRIBUTES")
                .map(resource_attributes)
                .unwrap_or_default()
        });
        for (name, _) in GIT_TAGS {
            tags.remove(name);
        }

        let mut retry_interval = time::Duration::MILLISECOND;
        let _ = RETRY_INTERVAL.parse(env, &mut retry_interval);

        Self {
            env: get(env, "DD_ENV")
                .map(str::to_owned)
                .or_else(|| tags.get("env").cloned())
                .unwrap_or_default(),
            hostname: hostname(env),
            tags: tags.into_iter().collect(),
            git_tags: git_tags(env, &dd_tags.unwrap_or_default()),
            service_mapping: get(env, "DD_SERVICE_MAPPING")
                .map(|v| pairs(v, ':'))
                .unwrap_or_default(),
            tracing_enabled: tracing_enabled(env),
            trace_id_128: flag("DD_TRACE_128_BIT_TRACEID_GENERATION_ENABLED", true),
            process_tags: flag("DD_EXPERIMENTAL_PROPAGATE_PROCESS_TAGS_ENABLED", true),
            attribute_schema: attribute_schema(env),
            sample_rate: sample_rate(env),
            rate_limit: number(env, "DD_TRACE_RATE_LIMIT", |v| *v >= 0.0).unwrap_or(100.0),
            // As in Go `http.Client`, zero means no timeout.
            timeout: match number(env, "DD_TRACE_AGENT_TIMEOUT", |_| true).unwrap_or(10) {
                0 => None,
                seconds => Some(Duration::from_secs(seconds)),
            },
            peer_service_mapping: get(env, "DD_TRACE_PEER_SERVICE_MAPPING")
                .map(|v| pairs(v, ':'))
                .unwrap_or_default(),
            retries: number(env, "DD_TRACE_SEND_RETRIES", |_| true).unwrap_or(0),
            retry_interval: retry_interval.try_into().unwrap_or_default(),
            logging_rate: Duration::from_secs(
                number(env, "DD_LOGGING_RATE", |_| true).unwrap_or(60),
            ),
        }
    }
}

pub(crate) fn propagator(env: &Env) -> Propagator {
    let mut common = get(env, "DD_TRACE_PROPAGATION_STYLE").map(str::to_owned);
    if let Some(styles) = get(env, "OTEL_PROPAGATORS") {
        match &common {
            Some(dd) => warn_hidden("OTEL_PROPAGATORS", "DD_TRACE_PROPAGATION_STYLE", dd),
            None => common = Some(otel_propagators(styles)),
        }
    }
    let common = common.unwrap_or_default();

    let mut max_tags_len =
        number(env, "DD_TRACE_X_DATADOG_TAGS_MAX_LENGTH", |_| true).unwrap_or(MAX_TAGS_LEN);
    if !(0..=MAX_TAGS_LEN).contains(&max_tags_len) {
        let valid = max_tags_len.clamp(0, MAX_TAGS_LEN);
        warn(format_args!(
            "Invalid value {max_tags_len} for DD_TRACE_X_DATADOG_TAGS_MAX_LENGTH. \
             Setting to {valid}."
        ));
        max_tags_len = valid;
    }

    Propagator::new(
        get(env, "DD_TRACE_PROPAGATION_STYLE_INJECT").unwrap_or(&common),
        get(env, "DD_TRACE_PROPAGATION_STYLE_EXTRACT").unwrap_or(&common),
        get(env, "DD_TRACE_PROPAGATION_EXTRACT_FIRST")
            .and_then(parse_bool)
            .unwrap_or(false),
        get(env, "DD_TRACE_PROPAGATION_BEHAVIOR_EXTRACT").unwrap_or_default(),
        max_tags_len as usize,
    )
}

/// Go does not tell an empty variable from an absent one.
pub(crate) fn get<'e>(env: &'e Env, name: &str) -> Option<&'e str> {
    env.get(name).filter(|value| !value.is_empty())
}

/// Go `strconv.ParseBool`.
pub(crate) fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

fn number<T: std::str::FromStr>(env: &Env, name: &str, valid: fn(&T) -> bool) -> Option<T> {
    let value = get(env, name)?;
    let number = value.parse().ok().filter(valid);
    if number.is_none() {
        warn(format_args!("ignoring {name}: invalid value {value}"));
    }
    number
}

fn warn_hidden(otel: &str, dd: &str, value: &str) {
    warn(format_args!(
        "Both {otel:?} and {dd:?} are set, using {dd}={value}"
    ));
}

/// Parses pairs that are separated by commas, or by spaces if there is no
/// comma.
fn pairs(s: &str, delimiter: char) -> BTreeMap<String, String> {
    let separator = if s.contains(',') { ',' } else { ' ' };
    s.split(separator)
        .filter_map(|pair| {
            let (key, value) = pair.split_once(delimiter).unwrap_or((pair, ""));
            let key = key.trim();
            (!key.is_empty()).then(|| (key.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn resource_attributes(s: &str) -> BTreeMap<String, String> {
    let mut attributes = pairs(s, '=');
    for (name, tag) in [
        ("service.name", "service"),
        ("service.version", "version"),
        ("deployment.environment", "env"),
        // It wins over the old name.
        ("deployment.environment.name", "env"),
    ] {
        if let Some(value) = attributes.remove(name)
            && !(tag == "env" && value.is_empty())
        {
            attributes.insert(tag.to_owned(), value);
        }
    }
    attributes
}

fn tracing_enabled(env: &Env) -> bool {
    if let Some(enabled) = get(env, "DD_TRACE_ENABLED").and_then(parse_bool) {
        return enabled;
    }

    if let Some(value) = get(env, "OTEL_SDK_DISABLED") {
        match parse_bool(value.trim()) {
            Some(true) => return false,
            Some(false) => {}
            None => warn(format_args!(
                "the following configuration is not supported: OTEL_SDK_DISABLED={value}"
            )),
        }
    }
    if let Some(value) = get(env, "OTEL_TRACES_EXPORTER") {
        match &*value.to_lowercase() {
            v if v.trim() == "none" => return false,
            v if v.trim() == "otlp" => {}
            _ => warn(format_args!(
                "the following configuration is not supported: OTEL_TRACES_EXPORTER={value}"
            )),
        }
    }
    true
}

fn sample_rate(env: &Env) -> Option<f64> {
    let is_rate = |rate: &f64| (0.0..=1.0).contains(rate);

    let rate = number(env, "DD_TRACE_SAMPLE_RATE", is_rate);
    let Some(sampler) = get(env, "OTEL_TRACES_SAMPLER") else {
        return rate;
    };
    if let Some(dd) = get(env, "DD_TRACE_SAMPLE_RATE") {
        warn_hidden("OTEL_TRACES_SAMPLER", "DD_TRACE_SAMPLE_RATE", dd);
    }
    if rate.is_some() {
        return rate;
    }

    let sampler = sampler.trim().to_lowercase();
    let name = if sampler.starts_with("parentbased_") {
        sampler
    } else {
        warn(format_args!(
            "The following configuration is not supported: OTEL_TRACES_SAMPLER={sampler}. \
             parentbased_{sampler} will be used"
        ));
        format!("parentbased_{sampler}")
    };
    match &*name {
        "parentbased_always_on" => Some(1.0),
        "parentbased_always_off" => Some(0.0),
        "parentbased_traceidratio" if get(env, "OTEL_TRACES_SAMPLER_ARG").is_none() => Some(1.0),
        "parentbased_traceidratio" => number(env, "OTEL_TRACES_SAMPLER_ARG", is_rate),
        _ => {
            warn(format_args!("unknown sampling configuration {name}"));
            None
        }
    }
}

fn otel_propagators(styles: &str) -> String {
    let styles: Vec<&str> = styles
        .split(',')
        .filter_map(|style| match &*style.trim().to_lowercase() {
            "tracecontext" => Some("tracecontext"),
            "b3" => Some("b3 single header"),
            "b3multi" => Some("b3multi"),
            "datadog" => Some("datadog"),
            "none" => Some("none"),
            style => {
                warn(format_args!(
                    "Invalid configuration: {style:?} is not supported. \
                     This propagation style will be ignored."
                ));
                None
            }
        })
        .collect();
    styles.join(",")
}

fn attribute_schema(env: &Env) -> f64 {
    let Some(schema) = get(env, "DD_TRACE_SPAN_ATTRIBUTE_SCHEMA") else {
        return 0.0;
    };
    match &*schema.to_lowercase() {
        "v0" => 0.0,
        "v1" => 1.0,
        _ => {
            warn(format_args!(
                "DD_TRACE_SPAN_ATTRIBUTE_SCHEMA={schema} is not a valid value, ignoring"
            ));
            0.0
        }
    }
}

fn hostname(env: &Env) -> Option<String> {
    if let Some(name) = env.get("DD_TRACE_SOURCE_HOSTNAME") {
        return Some(name.to_owned()).filter(|name| !name.is_empty());
    }
    if get(env, "DD_TRACE_REPORT_HOSTNAME").and_then(parse_bool) != Some(true) {
        return None;
    }
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty());
    if name.is_none() {
        warn("unable to look up hostname");
    }
    name
}

/// The names of a tag in the variables and in a trace.
const GIT_TAGS: [(&str, &str); 3] = [
    ("git.repository_url", "_dd.git.repository_url"),
    ("git.commit.sha", "_dd.git.commit.sha"),
    ("go_path", "_dd.go_path"),
];

fn git_tags(env: &Env, tags: &BTreeMap<String, String>) -> Vec<(&'static str, String)> {
    let enabled = get(env, "DD_TRACE_GIT_METADATA_ENABLED").and_then(parse_bool);
    if enabled == Some(false) {
        return Vec::new();
    }
    let variables = [
        get(env, "DD_GIT_REPOSITORY_URL"),
        get(env, "DD_GIT_COMMIT_SHA"),
        None,
    ];

    GIT_TAGS
        .into_iter()
        .zip(variables)
        .filter_map(|((name, tag), variable)| {
            let value = variable.or_else(|| tags.get(name).map(String::as_str))?;
            let value = if name == "git.repository_url" {
                without_credentials(value)
            } else {
                value.to_owned()
            };
            (!value.is_empty()).then_some((tag, value))
        })
        .collect()
}

fn without_credentials(value: &str) -> String {
    match Url::parse(value) {
        Ok(mut url) if !url.username().is_empty() || url.password().is_some() => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.into()
        }
        _ => value.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        Settings::new(&Env::from_pairs(pairs.iter().copied()))
    }

    #[test]
    fn has_defaults() {
        let s = settings(&[]);
        assert!(s.tracing_enabled && s.trace_id_128 && s.process_tags);
        assert_eq!((s.sample_rate, s.rate_limit), (None, 100.0));
        assert_eq!((s.timeout, s.retries), (Some(Duration::from_secs(10)), 0));
        assert_eq!(s.retry_interval, Duration::from_millis(1));
        assert_eq!(s.logging_rate, Duration::from_secs(60));
        assert!(s.env.is_empty() && s.tags.is_empty() && s.git_tags.is_empty());
        assert!(s.hostname.is_none());
    }

    #[test]
    fn reads_timeout() {
        for (value, want) in [("0", None), ("3", Some(3)), ("-1", Some(10))] {
            let got = settings(&[("DD_TRACE_AGENT_TIMEOUT", value)]).timeout;
            assert_eq!(got, want.map(Duration::from_secs), "{value}");
        }
    }

    #[test]
    fn enables_tracing() {
        for (pairs, enabled) in [
            (&[("DD_TRACE_ENABLED", "false")][..], false),
            (&[("DD_TRACE_ENABLED", "bad")], true),
            (&[("OTEL_SDK_DISABLED", "true")], false),
            (&[("OTEL_SDK_DISABLED", "bad")], true),
            (&[("OTEL_TRACES_EXPORTER", " None")], false),
            (
                &[
                    ("OTEL_SDK_DISABLED", "false"),
                    ("OTEL_TRACES_EXPORTER", "none"),
                ],
                false,
            ),
            (
                &[("DD_TRACE_ENABLED", "true"), ("OTEL_SDK_DISABLED", "true")],
                true,
            ),
        ] {
            assert_eq!(settings(pairs).tracing_enabled, enabled, "{pairs:?}");
        }
    }

    #[test]
    fn reads_sample_rate() {
        for (pairs, rate) in [
            (&[("DD_TRACE_SAMPLE_RATE", "0.5")][..], Some(0.5)),
            (&[("DD_TRACE_SAMPLE_RATE", "-1")], None),
            (&[("OTEL_TRACES_SAMPLER", "always_on")], Some(1.0)),
            (
                &[("OTEL_TRACES_SAMPLER", "parentbased_always_off")],
                Some(0.0),
            ),
            (&[("OTEL_TRACES_SAMPLER", "traceidratio")], Some(1.0)),
            (&[("OTEL_TRACES_SAMPLER", "other")], None),
            (
                &[
                    ("OTEL_TRACES_SAMPLER", "traceidratio"),
                    ("OTEL_TRACES_SAMPLER_ARG", "0.25"),
                ],
                Some(0.25),
            ),
            (
                &[
                    ("DD_TRACE_SAMPLE_RATE", "0.5"),
                    ("OTEL_TRACES_SAMPLER", "always_off"),
                ],
                Some(0.5),
            ),
        ] {
            assert_eq!(settings(pairs).sample_rate, rate, "{pairs:?}");
        }
    }

    #[test]
    fn reads_tags() {
        let s = settings(&[(
            "OTEL_RESOURCE_ATTRIBUTES",
            "deployment.environment=old, deployment.environment.name=new,service.name=s,a=b=c",
        )]);
        assert_eq!(s.env, "new");
        let own = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(
            s.tags,
            [own("a", "b=c"), own("env", "new"), own("service", "s")]
        );

        let s = settings(&[("DD_TAGS", "env:tag a:b:c d"), ("DD_ENV", "variable")]);
        assert_eq!(s.env, "variable");
        assert_eq!(s.tags, [own("a", "b:c"), own("d", ""), own("env", "tag")]);
    }

    #[test]
    fn hides_credentials() {
        for (url, want) in [
            ("https://user:pass@a.com/b.git", "https://a.com/b.git"),
            ("https://token@a.com/b.git", "https://a.com/b.git"),
            ("https://a.com", "https://a.com"),
            ("git@a.com:b/c.git", "git@a.com:b/c.git"),
        ] {
            assert_eq!(without_credentials(url), want);
        }
    }
}
