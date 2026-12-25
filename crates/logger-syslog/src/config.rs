use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
    /// Above every level that the logger has: `crit` sends only such records.
    Critical,
}

static LEVEL_MAP: [(&str, Level); 5] = [
    ("debug", Level::Debug),
    ("info", Level::Info),
    ("warn", Level::Warn),
    ("error", Level::Error),
    ("crit", Level::Critical),
];

static IMGPROXY_SYSLOG_ENABLE: env::Bool = env::bool("IMGPROXY_SYSLOG_ENABLE");
static IMGPROXY_SYSLOG_LEVEL: env::Enum<Level> = env::enum_("IMGPROXY_SYSLOG_LEVEL", &LEVEL_MAP);
static IMGPROXY_SYSLOG_NETWORK: env::String = env::string("IMGPROXY_SYSLOG_NETWORK");
static IMGPROXY_SYSLOG_ADDRESS: env::String = env::string("IMGPROXY_SYSLOG_ADDRESS");
static IMGPROXY_SYSLOG_TAG: env::String = env::string("IMGPROXY_SYSLOG_TAG");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub enabled: bool,
    pub level: Level,
    /// The local syslog if it is empty.
    pub network: String,
    pub addr: String,
    pub tag: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            level: Level::Info,
            network: String::new(),
            addr: String::new(),
            tag: "imgproxy".to_owned(),
        }
    }
}

impl Config {
    /// `level` is the level of the logger, which is the default here.
    pub fn load_from_env(env: &Env, level: Level) -> Result<Self> {
        let mut c = Self {
            level,
            ..Self::default()
        };

        env::join([
            IMGPROXY_SYSLOG_ENABLE.parse(env, &mut c.enabled),
            IMGPROXY_SYSLOG_NETWORK.parse(env, &mut c.network),
            IMGPROXY_SYSLOG_ADDRESS.parse(env, &mut c.addr),
            IMGPROXY_SYSLOG_TAG.parse(env, &mut c.tag),
            IMGPROXY_SYSLOG_LEVEL.parse(env, &mut c.level),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        if self.enabled && !self.network.is_empty() && self.addr.is_empty() {
            return Err(Error::text(
                "syslog address is required if syslog network is set",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_from_env() {
        let c = Config::load_from_env(&Env::default(), Level::Warn).unwrap();
        assert_eq!(
            c,
            Config {
                level: Level::Warn,
                ..Config::default()
            }
        );

        let c = Config::load_from_env(
            &Env::from_pairs([
                ("IMGPROXY_SYSLOG_ENABLE", "true"),
                ("IMGPROXY_SYSLOG_LEVEL", "CRIT"),
                ("IMGPROXY_SYSLOG_NETWORK", "udp"),
                ("IMGPROXY_SYSLOG_ADDRESS", "localhost:514"),
                ("IMGPROXY_SYSLOG_TAG", "tag"),
            ]),
            Level::Info,
        )
        .unwrap();
        assert_eq!(
            c,
            Config {
                enabled: true,
                level: Level::Critical,
                network: "udp".to_owned(),
                addr: "localhost:514".to_owned(),
                tag: "tag".to_owned(),
            }
        );

        let env = Env::from_pairs([("IMGPROXY_SYSLOG_LEVEL", "loud")]);
        assert!(Config::load_from_env(&env, Level::Info).is_err());
    }

    #[test]
    fn a_network_needs_an_address() {
        let mut c = Config {
            network: "udp".to_owned(),
            ..Config::default()
        };
        assert!(c.validate().is_ok());

        c.enabled = true;
        assert_eq!(
            c.validate().unwrap_err().to_string(),
            "syslog address is required if syslog network is set"
        );
    }
}
