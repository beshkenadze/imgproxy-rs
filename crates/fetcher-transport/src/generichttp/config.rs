use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use time::Duration;

use super::ProxyConfig;

static IMGPROXY_CLIENT_KEEP_ALIVE_TIMEOUT: env::Duration =
    env::duration("IMGPROXY_CLIENT_KEEP_ALIVE_TIMEOUT");
static IMGPROXY_IGNORE_SSL_VERIFICATION: env::Bool = env::bool("IMGPROXY_IGNORE_SSL_VERIFICATION");
static IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES: env::Bool =
    env::bool("IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES");
static IMGPROXY_ALLOW_LINK_LOCAL_SOURCE_ADDRESSES: env::Bool =
    env::bool("IMGPROXY_ALLOW_LINK_LOCAL_SOURCE_ADDRESSES");
static IMGPROXY_ALLOW_PRIVATE_SOURCE_ADDRESSES: env::Bool =
    env::bool("IMGPROXY_ALLOW_PRIVATE_SOURCE_ADDRESSES");

#[derive(Clone, Debug)]
pub struct Config {
    /// How long an idle connection stays open. Zero disables keep-alive.
    pub client_keep_alive_timeout: Duration,
    pub ignore_ssl_verification: bool,
    pub allow_loopback_source_addresses: bool,
    pub allow_link_local_source_addresses: bool,
    pub allow_private_source_addresses: bool,
    /// Go reads the proxy settings from the environment inside of the
    /// transport (`http.ProxyFromEnvironment`), so its config has no such field.
    pub proxy: ProxyConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            client_keep_alive_timeout: Duration::seconds(90),
            ignore_ssl_verification: false,
            allow_loopback_source_addresses: false,
            allow_link_local_source_addresses: false,
            allow_private_source_addresses: true,
            proxy: ProxyConfig::default(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self {
            proxy: ProxyConfig::load_from_env(env),
            ..Self::default()
        };

        env::join([
            IMGPROXY_CLIENT_KEEP_ALIVE_TIMEOUT.parse(env, &mut c.client_keep_alive_timeout),
            IMGPROXY_IGNORE_SSL_VERIFICATION.parse(env, &mut c.ignore_ssl_verification),
            IMGPROXY_ALLOW_LINK_LOCAL_SOURCE_ADDRESSES
                .parse(env, &mut c.allow_link_local_source_addresses),
            IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES
                .parse(env, &mut c.allow_loopback_source_addresses),
            IMGPROXY_ALLOW_PRIVATE_SOURCE_ADDRESSES
                .parse(env, &mut c.allow_private_source_addresses),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        if self.client_keep_alive_timeout.is_negative() {
            return Err(IMGPROXY_CLIENT_KEEP_ALIVE_TIMEOUT.error_zero_or_negative());
        }

        Ok(())
    }
}
