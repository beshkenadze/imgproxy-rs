use std::time::Duration;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};

use crate::settings;

const DOCS_URL: &str = "https://docs.datadoghq.com/tracing/trace_collection/library_config/go";

static ENABLE: env::Bool = env::bool("IMGPROXY_DATADOG_ENABLE");
static ENABLE_ADDITIONAL_METRICS: env::Bool =
    env::bool("IMGPROXY_DATADOG_ENABLE_ADDITIONAL_METRICS");
static PROPAGATE_EXTERNAL: env::Bool = env::bool("IMGPROXY_DATADOG_PROPAGATE_EXTERNAL");

static SERVICE: env::String = env::string("DD_SERVICE").with_docs_url(DOCS_URL);
static TRACE_STARTUP_LOGS: env::Bool = env::bool("DD_TRACE_STARTUP_LOGS").with_docs_url(DOCS_URL);
static AGENT_HOST: env::String = env::string("DD_AGENT_HOST").with_docs_url(DOCS_URL);
static TRACE_AGENT_PORT: env::Int = env::int("DD_TRACE_AGENT_PORT").with_docs_url(DOCS_URL);
static DOGSTATSD_PORT: env::Int = env::int("DD_DOGSTATSD_PORT").with_docs_url(DOCS_URL);

#[derive(Clone, Debug)]
pub struct Config {
    pub enable: bool,
    pub enable_metrics: bool,
    /// Whether to add the tracing headers to the requests to external services.
    pub propagate_ext: bool,
    pub service: String,
    pub trace_startup_logs: bool,
    pub agent_host: String,
    pub trace_port: i64,
    pub statsd_port: i64,
    pub metrics_interval: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enable: false,
            enable_metrics: false,
            propagate_ext: false,
            service: "imgproxy".to_owned(),
            trace_startup_logs: false,
            agent_host: "localhost".to_owned(),
            trace_port: 8126,
            statsd_port: 8125,
            metrics_interval: Duration::from_secs(10),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            ENABLE.parse(env, &mut c.enable),
            ENABLE_ADDITIONAL_METRICS.parse(env, &mut c.enable_metrics),
            PROPAGATE_EXTERNAL.parse(env, &mut c.propagate_ext),
            SERVICE.parse(env, &mut c.service),
            TRACE_STARTUP_LOGS.parse(env, &mut c.trace_startup_logs),
            AGENT_HOST.parse(env, &mut c.agent_host),
            TRACE_AGENT_PORT.parse(env, &mut c.trace_port),
            DOGSTATSD_PORT.parse(env, &mut c.statsd_port),
        ])?;

        // The tracer of Go reads these variables only when Datadog is on.
        if c.enable
            && let Some(name) = settings::not_ported(env)
        {
            return Err(Error::text(format!(
                "{name} is set, but its feature is not ported to imgproxy-rs"
            )));
        }

        Ok(c)
    }

    pub fn enabled(&self) -> bool {
        self.enable
    }

    /// As in Go, nobody calls it.
    pub fn validate(&self) -> Result<()> {
        if !self.enabled() {
            return Ok(());
        }

        if self.service.is_empty() {
            return Err(SERVICE.error_empty());
        }

        for (port, desc) in [
            (self.trace_port, &TRACE_AGENT_PORT),
            (self.statsd_port, &DOGSTATSD_PORT),
        ] {
            if !(1..=65535).contains(&port) {
                return Err(desc.error_range());
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_from_env() {
        let c = Config::load_from_env(&Env::default()).unwrap();
        assert!(!c.enabled() && !c.trace_startup_logs);
        assert_eq!((c.trace_port, c.statsd_port), (8126, 8125));

        let c = Config::load_from_env(&Env::from_pairs([
            ("IMGPROXY_DATADOG_ENABLE", "true"),
            ("IMGPROXY_DATADOG_ENABLE_ADDITIONAL_METRICS", "true"),
            ("IMGPROXY_DATADOG_PROPAGATE_EXTERNAL", "true"),
            ("DD_SERVICE", "my-service"),
            ("DD_TRACE_STARTUP_LOGS", "true"),
            ("DD_AGENT_HOST", "agent"),
            ("DD_TRACE_AGENT_PORT", "1"),
            ("DD_DOGSTATSD_PORT", "2"),
        ]))
        .unwrap();
        assert!(c.enable && c.enable_metrics && c.propagate_ext && c.trace_startup_logs);
        assert_eq!((&*c.service, &*c.agent_host), ("my-service", "agent"));
        assert_eq!((c.trace_port, c.statsd_port), (1, 2));
        c.validate().unwrap();
    }

    #[test]
    fn rejects_what_is_not_ported() {
        for (name, value, rejected) in [
            ("DD_APPSEC_ENABLED", "true", true),
            ("DD_APPSEC_ENABLED", "false", false),
            ("DD_APM_TRACING_ENABLED", "false", true),
            ("DD_APM_TRACING_ENABLED", "true", false),
            ("DD_TRACE_SAMPLING_RULES", "[]", true),
            ("DD_TRACE_SAMPLING_RULES", "", false),
            ("DD_TRACE_STATS_COMPUTATION_ENABLED", "true", true),
            ("DD_TRACE_STATS_COMPUTATION_ENABLED", "false", false),
            ("DD_RUNTIME_METRICS_V2_ENABLED", "true", true),
            ("DD_RUNTIME_METRICS_V2_ENABLED", "false", false),
            ("DD_TRACE_AGENT_PROTOCOL_VERSION", "1.0", true),
            ("DD_TRACE_AGENT_PROTOCOL_VERSION", "0.4", false),
            ("DD_TRACE_PEER_SERVICE_DEFAULTS_ENABLED", "true", true),
            ("DD_TRACE_PEER_SERVICE_DEFAULTS_ENABLED", "false", false),
            ("OTEL_TRACES_EXPORTER", "otlp", true),
            ("OTEL_TRACES_EXPORTER", "none", false),
        ] {
            Config::load_from_env(&Env::from_pairs([(name, value)])).unwrap();

            let env = Env::from_pairs([("IMGPROXY_DATADOG_ENABLE", "1"), (name, value)]);
            match Config::load_from_env(&env) {
                Ok(_) => assert!(!rejected, "{name}={value}"),
                Err(err) => {
                    assert!(rejected && err.to_string().starts_with(&format!("{name} is set")));
                }
            }
        }
    }

    #[test]
    fn validates() {
        let valid = Config {
            enable: true,
            ..Config::default()
        };
        valid.validate().unwrap();

        let c = Config {
            service: String::new(),
            ..valid.clone()
        };
        assert!(c.validate().is_err());
        assert!(Config { enable: false, ..c }.validate().is_ok());

        for port in [0, 65536] {
            let c = Config {
                trace_port: port,
                ..valid.clone()
            };
            assert!(c.validate().is_err());
            let c = Config {
                statsd_port: port,
                ..valid.clone()
            };
            assert!(c.validate().is_err());
        }
    }
}
