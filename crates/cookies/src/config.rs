use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

pub static IMGPROXY_COOKIE_PASSTHROUGH: env::Bool = env::bool("IMGPROXY_COOKIE_PASSTHROUGH");
pub static IMGPROXY_COOKIE_PASSTHROUGH_ALL: env::Bool =
    env::bool("IMGPROXY_COOKIE_PASSTHROUGH_ALL");
pub static IMGPROXY_COOKIE_BASE_URL: env::String = env::string("IMGPROXY_COOKIE_BASE_URL");

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub cookie_passthrough: bool,
    pub cookie_passthrough_all: bool,
    pub cookie_base_url: String,
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_COOKIE_PASSTHROUGH.parse(env, &mut c.cookie_passthrough),
            IMGPROXY_COOKIE_PASSTHROUGH_ALL.parse(env, &mut c.cookie_passthrough_all),
            IMGPROXY_COOKIE_BASE_URL.parse(env, &mut c.cookie_base_url),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}
