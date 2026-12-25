use std::time::Duration;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static SERVICE_NAME: env::String = env::string("IMGPROXY_CLOUD_WATCH_SERVICE_NAME");
static NAMESPACE: env::String = env::string("IMGPROXY_CLOUD_WATCH_NAMESPACE");
static REGION: env::String = env::string("IMGPROXY_CLOUD_WATCH_REGION");

#[derive(Clone, Debug)]
pub struct Config {
    /// CloudWatch is on if it is not empty.
    pub service_name: String,
    pub namespace: String,
    pub region: String,
    pub metrics_interval: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            service_name: String::new(),
            namespace: "imgproxy".to_owned(),
            region: String::new(),
            metrics_interval: Duration::from_secs(10),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            SERVICE_NAME.parse(env, &mut c.service_name),
            NAMESPACE.parse(env, &mut c.namespace),
            REGION.parse(env, &mut c.region),
        ])?;

        Ok(c)
    }

    pub fn enabled(&self) -> bool {
        !self.service_name.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}
