use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};
use time::Duration;

const DOCS_URL: &str = "https://opentelemetry.io/docs/languages/sdk-configuration/otlp-exporter/";

/// The levels of Go `slog`.
static LOG_LEVEL_MAP: &[(&str, Option<i64>)] = &[
    ("debug", Some(-4)),
    ("info", Some(0)),
    ("warn", Some(4)),
    ("error", Some(8)),
];

static PROTOCOL_MAP: &[(&str, Option<Protocol>)] = &[
    ("grpc", Some(Protocol::Grpc)),
    ("http/protobuf", Some(Protocol::HttpProtobuf)),
    ("http", Some(Protocol::HttpProtobuf)),
    ("https", Some(Protocol::HttpProtobuf)),
];

static ENABLE: env::Bool = env::bool("IMGPROXY_OPEN_TELEMETRY_ENABLE");
static ENABLE_METRICS: env::Bool = env::bool("IMGPROXY_OPEN_TELEMETRY_ENABLE_METRICS");
static ENABLE_LOGS: env::Bool = env::bool("IMGPROXY_OPEN_TELEMETRY_ENABLE_LOGS");
static LOGGER_NAME: env::String = env::string("IMGPROXY_OPEN_TELEMETRY_LOGGER_NAME");
static SERVER_CERT: env::String = env::string("IMGPROXY_OPEN_TELEMETRY_SERVER_CERT");
static CLIENT_CERT: env::String = env::string("IMGPROXY_OPEN_TELEMETRY_CLIENT_CERT");
static CLIENT_KEY: env::String = env::string("IMGPROXY_OPEN_TELEMETRY_CLIENT_KEY");
static TRACE_ID_GENERATOR: env::String = env::string("IMGPROXY_OPEN_TELEMETRY_TRACE_ID_GENERATOR");
static PROPAGATE_EXTERNAL: env::Bool = env::bool("IMGPROXY_OPEN_TELEMETRY_PROPAGATE_EXTERNAL");

static OTLP_PROTOCOL: env::Enum<Option<Protocol>> =
    env::enum_("OTEL_EXPORTER_OTLP_PROTOCOL", PROTOCOL_MAP).with_docs_url(DOCS_URL);
static OTLP_TRACES_PROTOCOL: env::Enum<Option<Protocol>> =
    env::enum_("OTEL_EXPORTER_OTLP_TRACES_PROTOCOL", PROTOCOL_MAP).with_docs_url(DOCS_URL);
static OTLP_METRICS_PROTOCOL: env::Enum<Option<Protocol>> =
    env::enum_("OTEL_EXPORTER_OTLP_METRICS_PROTOCOL", PROTOCOL_MAP).with_docs_url(DOCS_URL);
static OTLP_LOGS_PROTOCOL: env::Enum<Option<Protocol>> =
    env::enum_("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", PROTOCOL_MAP).with_docs_url(DOCS_URL);
static OTLP_TIMEOUT: env::Duration =
    env::duration_millis("OTEL_EXPORTER_OTLP_TIMEOUT").with_docs_url(DOCS_URL);
static OTLP_TRACES_TIMEOUT: env::Duration =
    env::duration_millis("OTEL_EXPORTER_OTLP_TRACES_TIMEOUT").with_docs_url(DOCS_URL);
static OTLP_METRICS_TIMEOUT: env::Duration =
    env::duration_millis("OTEL_EXPORTER_OTLP_METRICS_TIMEOUT").with_docs_url(DOCS_URL);
static OTLP_LOGS_TIMEOUT: env::Duration =
    env::duration_millis("OTEL_EXPORTER_OTLP_LOGS_TIMEOUT").with_docs_url(DOCS_URL);
static PROPAGATORS: env::StringSlice =
    env::string_slice("OTEL_PROPAGATORS").with_docs_url(DOCS_URL);
static LOG_LEVEL: env::Enum<Option<i64>> =
    env::enum_("OTEL_LOG_LEVEL", LOG_LEVEL_MAP).with_docs_url(DOCS_URL);

/// The variables of the Go SDK whose features the Rust SDK does not have.
const NOT_PORTED: &[&str] = &[
    "OTEL_METRIC_EXPORT_MAX_BATCH_SIZE",
    "OTEL_GO_X_OBSERVABILITY",
    "OTEL_GO_X_RESOURCE",
    "OTEL_GO_X_SELF_OBSERVABILITY",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Grpc,
    HttpProtobuf,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub enable: bool,
    pub enable_metrics: bool,
    pub enable_logs: bool,
    /// The minimum level of the exported logs, as a Go `slog` level. `None`
    /// stands for the level of the logger.
    pub log_level: Option<i64>,
    /// The instrumentation scope of the logs.
    pub logger_name: String,
    /// PEM, not a path.
    pub server_cert: String,
    pub client_cert: String,
    pub client_key: String,
    /// `xray` or `random`.
    pub trace_id_generator: String,
    /// Whether to add the tracing headers to the requests to external services.
    pub propagate_ext: bool,

    pub protocol: Option<Protocol>,
    pub traces_protocol: Option<Protocol>,
    pub metrics_protocol: Option<Protocol>,
    pub logs_protocol: Option<Protocol>,
    /// In Go, the timeouts limit only the creation of an exporter, which does
    /// not wait for the connection. The exporter reads the same variables again.
    pub conn_timeout: Duration,
    pub traces_conn_timeout: Duration,
    pub metrics_conn_timeout: Duration,
    pub logs_conn_timeout: Duration,
    pub propagators: Vec<String>,

    pub metrics_interval: std::time::Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enable: false,
            enable_metrics: false,
            enable_logs: false,
            log_level: None,
            logger_name: "imgproxy".to_owned(),
            server_cert: String::new(),
            client_cert: String::new(),
            client_key: String::new(),
            trace_id_generator: "xray".to_owned(),
            propagate_ext: false,
            protocol: Some(Protocol::Grpc),
            traces_protocol: None,
            metrics_protocol: None,
            logs_protocol: None,
            conn_timeout: Duration::seconds(10),
            traces_conn_timeout: Duration::ZERO,
            metrics_conn_timeout: Duration::ZERO,
            logs_conn_timeout: Duration::ZERO,
            propagators: vec!["tracecontext".to_owned(), "baggage".to_owned()],
            metrics_interval: std::time::Duration::from_secs(10),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            ENABLE.parse(env, &mut c.enable),
            ENABLE_METRICS.parse(env, &mut c.enable_metrics),
            ENABLE_LOGS.parse(env, &mut c.enable_logs),
            LOGGER_NAME.parse(env, &mut c.logger_name),
            SERVER_CERT.parse(env, &mut c.server_cert),
            CLIENT_CERT.parse(env, &mut c.client_cert),
            CLIENT_KEY.parse(env, &mut c.client_key),
            TRACE_ID_GENERATOR.parse(env, &mut c.trace_id_generator),
            PROPAGATE_EXTERNAL.parse(env, &mut c.propagate_ext),
            OTLP_PROTOCOL.parse(env, &mut c.protocol),
            OTLP_TRACES_PROTOCOL.parse(env, &mut c.traces_protocol),
            OTLP_METRICS_PROTOCOL.parse(env, &mut c.metrics_protocol),
            OTLP_LOGS_PROTOCOL.parse(env, &mut c.logs_protocol),
            OTLP_TIMEOUT.parse(env, &mut c.conn_timeout),
            OTLP_TRACES_TIMEOUT.parse(env, &mut c.traces_conn_timeout),
            OTLP_METRICS_TIMEOUT.parse(env, &mut c.metrics_conn_timeout),
            OTLP_LOGS_TIMEOUT.parse(env, &mut c.logs_conn_timeout),
            PROPAGATORS.parse(env, &mut c.propagators),
            LOG_LEVEL.parse(env, &mut c.log_level),
        ])?;

        // Go accepts these variables while OpenTelemetry is off.
        if c.enable
            && let Some(name) = NOT_PORTED
                .iter()
                .find(|name| env.get(name).is_some_and(|v| !v.is_empty()))
        {
            return Err(Error::text(format!(
                "{name} is set, but its feature is not ported to imgproxy-rs"
            )));
        }

        for pem in [&mut c.server_cert, &mut c.client_cert, &mut c.client_key] {
            *pem = pem.replace("\\n", "\n");
        }

        Ok(c)
    }

    pub fn enabled(&self) -> bool {
        self.enable
    }

    pub fn validate(&self) -> Result<()> {
        if !self.enabled() {
            return Ok(());
        }

        if !self.conn_timeout.is_positive() {
            return Err(OTLP_TIMEOUT.error_zero_or_negative());
        }

        if self.protocol.is_none() {
            return Err(OTLP_PROTOCOL.error_empty());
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
        assert!(!c.enabled());
        assert_eq!(c.protocol, Some(Protocol::Grpc));
        assert_eq!(c.propagators, ["tracecontext", "baggage"]);

        let c = Config::load_from_env(&Env::from_pairs([
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "true"),
            ("IMGPROXY_OPEN_TELEMETRY_SERVER_CERT", "a\\nb"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "https"),
            ("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", "grpc"),
            ("OTEL_EXPORTER_OTLP_TRACES_TIMEOUT", "1500"),
            ("OTEL_PROPAGATORS", "b3,jaeger"),
            ("OTEL_LOG_LEVEL", "WARN"),
        ]))
        .unwrap();
        assert!(c.enabled());
        assert_eq!(c.server_cert, "a\nb");
        assert_eq!(c.protocol, Some(Protocol::HttpProtobuf));
        assert_eq!(c.logs_protocol, Some(Protocol::Grpc));
        assert_eq!(c.traces_conn_timeout, Duration::milliseconds(1500));
        assert_eq!(c.propagators, ["b3", "jaeger"]);
        assert_eq!(c.log_level, Some(4));
        c.validate().unwrap();
    }

    #[test]
    fn rejects_what_is_not_ported() {
        let mut pairs = vec![("OTEL_METRIC_EXPORT_MAX_BATCH_SIZE", "10")];
        Config::load_from_env(&Env::from_pairs(pairs.clone())).unwrap();

        pairs.push(("IMGPROXY_OPEN_TELEMETRY_ENABLE", "1"));
        let err = Config::load_from_env(&Env::from_pairs(pairs)).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("OTEL_METRIC_EXPORT_MAX_BATCH_SIZE is set"),
            "{err}"
        );
    }

    #[test]
    fn validates() {
        let c = Config {
            enable: true,
            conn_timeout: Duration::ZERO,
            ..Config::default()
        };
        assert!(c.validate().is_err());
        assert!(Config { enable: false, ..c }.validate().is_ok());
    }
}
