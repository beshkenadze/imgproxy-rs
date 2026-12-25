use std::io::IsTerminal;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_logger_syslog as syslog;

use crate::Level;
use crate::syslog::syslog_level;

/// The log format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// `key=value` pairs.
    #[default]
    Structured,
    /// Human-readable, with colors.
    Pretty,
    Json,
    /// JSON for Google Cloud Platform.
    Gcp,
}

static IMGPROXY_LOG_FORMAT: env::Enum<Format> = env::enum_(
    "IMGPROXY_LOG_FORMAT",
    &[
        ("pretty", Format::Pretty),
        ("structured", Format::Structured),
        ("json", Format::Json),
        ("gcp", Format::Gcp),
    ],
);
static IMGPROXY_LOG_LEVEL: env::Enum<Level> = env::enum_(
    "IMGPROXY_LOG_LEVEL",
    &[
        ("debug", Level::Debug),
        ("info", Level::Info),
        ("warn", Level::Warn),
        ("error", Level::Error),
    ],
);

pub(crate) static IMGPROXY_FAIL_ON_DEPRECATION: env::Bool =
    env::bool("IMGPROXY_FAIL_ON_DEPRECATION");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub level: Level,
    pub format: Format,
    pub syslog: syslog::Config,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            level: Level::Info,
            format: if std::io::stdout().is_terminal() {
                Format::Pretty
            } else {
                Format::Structured
            },
            syslog: syslog::Config::default(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        let logger = env::join([
            IMGPROXY_LOG_FORMAT.parse(env, &mut c.format),
            IMGPROXY_LOG_LEVEL.parse(env, &mut c.level),
        ]);
        let syslog = syslog::Config::load_from_env(env, syslog_level(c.level))
            .map(|config| c.syslog = config);
        env::join([logger, syslog])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        self.syslog.validate()
    }
}
