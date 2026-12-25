use std::fmt;

use imgproxy_base::VERSION;
use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

use crate::dsn;

static IMGPROXY_SENTRY_DSN: env::String = env::string("IMGPROXY_SENTRY_DSN");
static IMGPROXY_SENTRY_RELEASE: env::String = env::string("IMGPROXY_SENTRY_RELEASE");
static IMGPROXY_SENTRY_ENVIRONMENT: env::String = env::string("IMGPROXY_SENTRY_ENVIRONMENT");

#[derive(Clone)]
pub struct Config {
    /// The reporter is disabled if it is empty.
    pub dsn: String,
    pub release: String,
    pub environment: String,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("dsn", &dsn::redact(&self.dsn))
            .field("release", &self.release)
            .field("environment", &self.environment)
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dsn: String::new(),
            release: format!("imgproxy@{VERSION}"),
            environment: "production".to_owned(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_SENTRY_DSN.parse(env, &mut c.dsn),
            IMGPROXY_SENTRY_RELEASE.parse(env, &mut c.release),
            IMGPROXY_SENTRY_ENVIRONMENT.parse(env, &mut c.environment),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_does_not_show_the_keys() {
        let config = Config {
            dsn: "https://public:SUPERSECRET@example.com/7".to_owned(),
            release: "r".to_owned(),
            environment: "e".to_owned(),
        };
        assert_eq!(
            format!("{config:?}"),
            r#"Config { dsn: "https://xxxxx@example.com/7", release: "r", environment: "e" }"#
        );
    }
}
