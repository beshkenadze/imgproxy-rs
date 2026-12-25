use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

pub static IMGPROXY_PROMETHEUS_BIND: env::String = env::string("IMGPROXY_PROMETHEUS_BIND");
static IMGPROXY_PROMETHEUS_NAMESPACE: env::String = env::string("IMGPROXY_PROMETHEUS_NAMESPACE");

#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The bind address of the metrics server.
    pub bind: String,
    /// The prefix of the metric names.
    pub namespace: String,
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_PROMETHEUS_BIND.parse(env, &mut c.bind),
            IMGPROXY_PROMETHEUS_NAMESPACE.parse(env, &mut c.namespace),
        ])?;

        Ok(c)
    }

    pub fn enabled(&self) -> bool {
        !self.bind.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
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

        let c = Config::load_from_env(&Env::from_pairs([
            ("IMGPROXY_PROMETHEUS_BIND", ":8081"),
            ("IMGPROXY_PROMETHEUS_NAMESPACE", "imgproxy"),
        ]))
        .unwrap();
        assert!(c.enabled());
        assert_eq!(c.bind, ":8081");
        assert_eq!(c.namespace, "imgproxy");
    }
}
