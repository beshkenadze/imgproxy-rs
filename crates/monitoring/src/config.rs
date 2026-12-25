use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static IMGPROXY_PROMETHEUS_BIND: env::String = env::string("IMGPROXY_PROMETHEUS_BIND");
static IMGPROXY_NEW_RELIC_KEY: env::String = env::string("IMGPROXY_NEW_RELIC_KEY");
static IMGPROXY_DATADOG_ENABLE: env::Bool = env::bool("IMGPROXY_DATADOG_ENABLE");
static IMGPROXY_OPEN_TELEMETRY_ENABLE: env::Bool = env::bool("IMGPROXY_OPEN_TELEMETRY_ENABLE");
static IMGPROXY_CLOUD_WATCH_SERVICE_NAME: env::String =
    env::string("IMGPROXY_CLOUD_WATCH_SERVICE_NAME");

/// Empty because the backends are not ported.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Config {}

impl Config {
    /// Fails if a variable enables a backend: starting without the monitoring
    /// that the user asked for would go unnoticed.
    pub fn load_from_env(env: &Env) -> Result<Self> {
        env::join([
            reject_value(&IMGPROXY_PROMETHEUS_BIND, env),
            reject_value(&IMGPROXY_NEW_RELIC_KEY, env),
            reject_true(&IMGPROXY_DATADOG_ENABLE, env),
            reject_true(&IMGPROXY_OPEN_TELEMETRY_ENABLE, env),
            reject_value(&IMGPROXY_CLOUD_WATCH_SERVICE_NAME, env),
        ])?;

        Ok(Self::default())
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        Ok(())
    }
}

const NOT_SUPPORTED: &str = "this monitoring service is not ported to imgproxy-rs";

fn reject_value(desc: &env::String, env: &Env) -> Result<()> {
    let mut value = String::new();
    desc.parse(env, &mut value)?;

    if value.is_empty() {
        Ok(())
    } else {
        Err(desc.errorf(NOT_SUPPORTED))
    }
}

fn reject_true(desc: &env::Bool, env: &Env) -> Result<()> {
    let mut enabled = false;
    desc.parse(env, &mut enabled)?;

    if enabled {
        Err(desc.errorf(NOT_SUPPORTED))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_when_no_backend_is_enabled() {
        let env = Env::from_pairs([
            ("IMGPROXY_PROMETHEUS_BIND", ""),
            ("IMGPROXY_PROMETHEUS_NAMESPACE", "imgproxy"),
            ("IMGPROXY_DATADOG_ENABLE", "false"),
        ]);

        Config::load_from_env(&env).unwrap();
    }

    #[test]
    fn fails_when_a_backend_is_enabled() {
        for (name, value) in [
            ("IMGPROXY_PROMETHEUS_BIND", ":8081"),
            ("IMGPROXY_NEW_RELIC_KEY", "key"),
            ("IMGPROXY_DATADOG_ENABLE", "true"),
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "1"),
            ("IMGPROXY_CLOUD_WATCH_SERVICE_NAME", "service"),
        ] {
            let err = Config::load_from_env(&Env::from_pairs([(name, value)])).unwrap_err();
            assert!(err.to_string().contains(name), "{err}");
            assert!(err.to_string().contains("not ported"), "{err}");
        }
    }
}
