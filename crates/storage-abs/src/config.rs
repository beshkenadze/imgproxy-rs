use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

use crate::container::is_valid_container_name;

/// The environment variables of the storage.
#[derive(Clone, Copy, Default)]
pub struct ConfigDesc {
    pub name: env::String,
    pub endpoint: env::String,
    pub key: env::String,
    pub allowed_buckets: env::StringSlice,
    pub denied_buckets: env::StringSlice,
}

#[derive(Clone, Default)]
pub struct Config {
    /// The name of the storage account.
    pub name: String,
    pub endpoint: String,
    /// The shared key. Without it the default Azure credentials are used.
    pub key: String,
    pub allowed_buckets: Vec<String>,
    pub denied_buckets: Vec<String>,
    desc: ConfigDesc,
}

impl Config {
    pub fn load_from_env(desc: ConfigDesc, env: &Env) -> Result<Self> {
        let mut c = Self {
            desc,
            ..Self::default()
        };

        env::join([
            desc.name.parse(env, &mut c.name),
            desc.endpoint.parse(env, &mut c.endpoint),
            desc.key.parse(env, &mut c.key),
            desc.allowed_buckets.parse(env, &mut c.allowed_buckets),
            desc.denied_buckets.parse(env, &mut c.denied_buckets),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            return Err(self.desc.name.error_empty());
        }

        let invalid = |names: &[String]| {
            let name = names.iter().find(|name| !is_valid_container_name(name));
            name.cloned()
        };

        if let Some(name) = invalid(&self.allowed_buckets) {
            return Err(self.desc.allowed_buckets.errorf(format_args!(
                "invalid Azure Storage container name {name:?}"
            )));
        }
        if let Some(name) = invalid(&self.denied_buckets) {
            return Err(self.desc.denied_buckets.errorf(format_args!(
                "invalid Azure Storage container name: {name:?}"
            )));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validate_container_names() {
        let list = |name: &str| vec![name.to_owned()];

        let mut c = Config::default();
        assert!(c.validate().is_err());

        c.name = "account".to_owned();
        c.denied_buckets = list("denied?");
        assert!(c.validate().is_err());

        c.denied_buckets = list("denied");
        c.allowed_buckets = list("bad name");
        assert!(c.validate().is_err());

        c.allowed_buckets = list("allowed");
        c.validate().unwrap();
    }
}
