use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use time::Duration;

static IMGPROXY_SET_CANONICAL_HEADER: env::Bool = env::bool("IMGPROXY_SET_CANONICAL_HEADER");
static IMGPROXY_TTL: env::Int = env::int("IMGPROXY_TTL");
static IMGPROXY_FALLBACK_IMAGE_TTL: env::Int = env::int("IMGPROXY_FALLBACK_IMAGE_TTL");
static IMGPROXY_CACHE_CONTROL_PASSTHROUGH: env::Bool =
    env::bool("IMGPROXY_CACHE_CONTROL_PASSTHROUGH");
static IMGPROXY_WRITE_RESPONSE_TIMEOUT: env::Duration =
    env::duration("IMGPROXY_WRITE_RESPONSE_TIMEOUT");

#[derive(Clone, Debug)]
pub struct Config {
    pub set_canonical_header: bool,
    /// Default `max-age` of `Cache-Control`.
    pub default_ttl: i64,
    pub fallback_image_ttl: i64,
    /// Pass the `Cache-Control` header of the origin through.
    pub cache_control_passthrough: bool,
    pub write_response_timeout: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            set_canonical_header: false,
            default_ttl: 31_536_000,
            fallback_image_ttl: 0,
            cache_control_passthrough: false,
            write_response_timeout: Duration::seconds(10),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_SET_CANONICAL_HEADER.parse(env, &mut c.set_canonical_header),
            IMGPROXY_TTL.parse(env, &mut c.default_ttl),
            IMGPROXY_FALLBACK_IMAGE_TTL.parse(env, &mut c.fallback_image_ttl),
            IMGPROXY_CACHE_CONTROL_PASSTHROUGH.parse(env, &mut c.cache_control_passthrough),
            IMGPROXY_WRITE_RESPONSE_TIMEOUT.parse(env, &mut c.write_response_timeout),
        ])?;

        Ok(c)
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        if self.default_ttl < 0 {
            return Err(IMGPROXY_TTL.error_negative());
        }

        if self.fallback_image_ttl < 0 {
            return Err(IMGPROXY_FALLBACK_IMAGE_TTL.error_negative());
        }

        if self.write_response_timeout <= Duration::ZERO {
            return Err(IMGPROXY_WRITE_RESPONSE_TIMEOUT.error_zero_or_negative());
        }

        Ok(())
    }
}
