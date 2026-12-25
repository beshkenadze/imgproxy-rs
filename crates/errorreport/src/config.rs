use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static IMGPROXY_AIRBRAKE_PROJECT_KEY: env::String = env::string("IMGPROXY_AIRBRAKE_PROJECT_KEY");
static IMGPROXY_BUGSNAG_KEY: env::String = env::string("IMGPROXY_BUGSNAG_KEY");
static IMGPROXY_HONEYBADGER_KEY: env::String = env::string("IMGPROXY_HONEYBADGER_KEY");
static IMGPROXY_SENTRY_DSN: env::String = env::string("IMGPROXY_SENTRY_DSN");

/// Empty because the backends are not ported.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Config {}

impl Config {
    /// Fails if a variable enables a backend: starting without the error
    /// reporting that the user asked for would go unnoticed.
    pub fn load_from_env(env: &Env) -> Result<Self> {
        env::join(
            [
                &IMGPROXY_AIRBRAKE_PROJECT_KEY,
                &IMGPROXY_BUGSNAG_KEY,
                &IMGPROXY_HONEYBADGER_KEY,
                &IMGPROXY_SENTRY_DSN,
            ]
            .map(|desc| {
                let mut value = String::new();
                desc.parse(env, &mut value)?;

                if value.is_empty() {
                    Ok(())
                } else {
                    Err(desc.errorf("this error reporter is not ported to imgproxy-rs"))
                }
            }),
        )?;

        Ok(Self::default())
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_when_no_backend_is_enabled() {
        let env = Env::from_pairs([
            ("IMGPROXY_SENTRY_DSN", ""),
            ("IMGPROXY_SENTRY_ENVIRONMENT", "production"),
            ("IMGPROXY_AIRBRAKE_PROJECT_ID", "1"),
        ]);

        Config::load_from_env(&env).unwrap();
    }

    #[test]
    fn fails_when_a_backend_is_enabled() {
        for name in [
            "IMGPROXY_AIRBRAKE_PROJECT_KEY",
            "IMGPROXY_BUGSNAG_KEY",
            "IMGPROXY_HONEYBADGER_KEY",
            "IMGPROXY_SENTRY_DSN",
        ] {
            let err = Config::load_from_env(&Env::from_pairs([(name, "value")])).unwrap_err();
            assert!(err.to_string().contains(name), "{err}");
        }
    }
}
