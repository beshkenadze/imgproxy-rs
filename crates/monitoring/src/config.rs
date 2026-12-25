use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_monitoring_cloudwatch as cloudwatch;
use imgproxy_monitoring_datadog as datadog;
use imgproxy_monitoring_otel as otel;
use imgproxy_monitoring_prometheus as prometheus;

static IMGPROXY_NEW_RELIC_KEY: env::String = env::string("IMGPROXY_NEW_RELIC_KEY");

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub prometheus: prometheus::Config,
    pub datadog: datadog::Config,
    pub otel: otel::Config,
    pub cloudwatch: cloudwatch::Config,
}

impl Config {
    /// Fails if New Relic is on: starting without the monitoring that the user
    /// asked for would go unnoticed.
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            load(&mut c.prometheus, prometheus::Config::load_from_env(env)),
            reject_new_relic(env),
            load(&mut c.datadog, datadog::Config::load_from_env(env)),
            load(&mut c.otel, otel::Config::load_from_env(env)),
            load(&mut c.cloudwatch, cloudwatch::Config::load_from_env(env)),
        ])?;

        Ok(c)
    }

    /// As in Go, checks nothing. The backends check their own configs when they
    /// start, except for Datadog, which does not.
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

fn load<T>(field: &mut T, loaded: Result<T>) -> Result<()> {
    *field = loaded?;
    Ok(())
}

fn reject_new_relic(env: &Env) -> Result<()> {
    let mut key = String::new();
    IMGPROXY_NEW_RELIC_KEY.parse(env, &mut key)?;

    if key.is_empty() {
        Ok(())
    } else {
        Err(IMGPROXY_NEW_RELIC_KEY.errorf("this monitoring service is not ported to imgproxy-rs"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_backends() {
        let c = Config::load_from_env(&Env::from_pairs([
            ("IMGPROXY_PROMETHEUS_BIND", ":8081"),
            ("IMGPROXY_NEW_RELIC_KEY", ""),
            ("IMGPROXY_DATADOG_ENABLE", "true"),
            ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "1"),
            ("IMGPROXY_CLOUD_WATCH_SERVICE_NAME", "service"),
        ]))
        .unwrap();
        assert!(c.prometheus.enabled() && c.datadog.enabled());
        assert!(c.otel.enabled() && c.cloudwatch.enabled());
        c.validate().unwrap();
    }

    #[test]
    fn fails_when_new_relic_is_enabled() {
        let env = Env::from_pairs([("IMGPROXY_NEW_RELIC_KEY", "key")]);
        let err = Config::load_from_env(&env).unwrap_err().to_string();
        assert!(err.contains("IMGPROXY_NEW_RELIC_KEY"), "{err}");
        assert!(err.contains("not ported"), "{err}");
    }
}
