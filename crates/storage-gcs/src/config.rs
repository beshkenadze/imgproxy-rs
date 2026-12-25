use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

/// The environment variables of the storage.
#[derive(Clone, Copy, Default)]
pub struct ConfigDesc {
    pub key: env::String,
    pub endpoint: env::String,
    pub allowed_buckets: env::StringSlice,
    pub denied_buckets: env::StringSlice,
}

#[derive(Clone)]
pub struct Config {
    /// The JSON key of a service account.
    pub key: String,
    pub endpoint: String,
    pub read_only: bool,
    pub allowed_buckets: Vec<String>,
    pub denied_buckets: Vec<String>,
    /// Disables the authentication for tests.
    pub test_no_auth: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            key: String::new(),
            endpoint: String::new(),
            read_only: true,
            allowed_buckets: Vec::new(),
            denied_buckets: Vec::new(),
            test_no_auth: false,
        }
    }
}

impl Config {
    pub fn load_from_env(desc: ConfigDesc, env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            desc.key.parse(env, &mut c.key),
            desc.endpoint.parse(env, &mut c.endpoint),
            desc.allowed_buckets.parse(env, &mut c.allowed_buckets),
            desc.denied_buckets.parse(env, &mut c.denied_buckets),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}
