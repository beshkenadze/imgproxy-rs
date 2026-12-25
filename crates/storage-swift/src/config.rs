use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use time::Duration;

/// The environment variables of the storage.
#[derive(Clone, Copy, Default)]
pub struct ConfigDesc {
    pub username: env::String,
    pub api_key: env::String,
    pub auth_url: env::String,
    pub domain: env::String,
    pub tenant: env::String,
    pub auth_version: env::Int,
    pub connect_timeout: env::Duration,
    pub timeout: env::Duration,
    pub allowed_buckets: env::StringSlice,
    pub denied_buckets: env::StringSlice,
}

#[derive(Clone)]
pub struct Config {
    pub username: String,
    pub api_key: String,
    pub auth_url: String,
    /// Only for the authentication version 3.
    pub domain: String,
    /// Only for the authentication versions 2 and 3.
    pub tenant: String,
    /// Zero means the version in the URL.
    pub auth_version: i64,
    /// The time until the headers of an answer.
    pub connect_timeout: Duration,
    /// The time without data while a body is read.
    pub timeout: Duration,
    pub allowed_buckets: Vec<String>,
    pub denied_buckets: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            username: String::new(),
            api_key: String::new(),
            auth_url: String::new(),
            domain: String::new(),
            tenant: String::new(),
            auth_version: 0,
            connect_timeout: Duration::seconds(10),
            timeout: Duration::seconds(60),
            allowed_buckets: Vec::new(),
            denied_buckets: Vec::new(),
        }
    }
}

impl Config {
    pub fn load_from_env(desc: ConfigDesc, env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            desc.username.parse(env, &mut c.username),
            desc.api_key.parse(env, &mut c.api_key),
            desc.auth_url.parse(env, &mut c.auth_url),
            desc.domain.parse(env, &mut c.domain),
            desc.tenant.parse(env, &mut c.tenant),
            desc.auth_version.parse(env, &mut c.auth_version),
            desc.connect_timeout.parse(env, &mut c.connect_timeout),
            desc.timeout.parse(env, &mut c.timeout),
            desc.allowed_buckets.parse(env, &mut c.allowed_buckets),
            desc.denied_buckets.parse(env, &mut c.denied_buckets),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}
