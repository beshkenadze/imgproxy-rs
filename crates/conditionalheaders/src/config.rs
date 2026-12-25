use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use time::OffsetDateTime;

pub static IMGPROXY_USE_LAST_MODIFIED: env::Bool = env::bool("IMGPROXY_USE_LAST_MODIFIED");
pub static IMGPROXY_LAST_MODIFIED_BUSTER: env::DateTime =
    env::date_time("IMGPROXY_LAST_MODIFIED_BUSTER");
pub static IMGPROXY_USE_ETAG: env::Bool = env::bool("IMGPROXY_USE_ETAG");
pub static IMGPROXY_ETAG_BUSTER: env::String = env::string("IMGPROXY_ETAG_BUSTER");

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub last_modified_enabled: bool,
    pub last_modified_buster: Option<OffsetDateTime>,
    pub etag_enabled: bool,
    pub etag_buster: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            last_modified_enabled: true,
            last_modified_buster: None,
            etag_enabled: true,
            etag_buster: String::new(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_USE_LAST_MODIFIED.parse(env, &mut c.last_modified_enabled),
            IMGPROXY_USE_ETAG.parse(env, &mut c.etag_enabled),
            IMGPROXY_LAST_MODIFIED_BUSTER.parse(env, &mut c.last_modified_buster),
            IMGPROXY_ETAG_BUSTER.parse(env, &mut c.etag_buster),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}
