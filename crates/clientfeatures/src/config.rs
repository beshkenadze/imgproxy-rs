use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

pub static IMGPROXY_AUTO_WEBP: env::Bool = env::bool("IMGPROXY_AUTO_WEBP");
pub static IMGPROXY_ENFORCE_WEBP: env::Bool = env::bool("IMGPROXY_ENFORCE_WEBP");
pub static IMGPROXY_AUTO_AVIF: env::Bool = env::bool("IMGPROXY_AUTO_AVIF");
pub static IMGPROXY_ENFORCE_AVIF: env::Bool = env::bool("IMGPROXY_ENFORCE_AVIF");
pub static IMGPROXY_AUTO_JXL: env::Bool = env::bool("IMGPROXY_AUTO_JXL");
pub static IMGPROXY_ENFORCE_JXL: env::Bool = env::bool("IMGPROXY_ENFORCE_JXL");
pub static IMGPROXY_ENABLE_CLIENT_HINTS: env::Bool = env::bool("IMGPROXY_ENABLE_CLIENT_HINTS");

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub auto_webp: bool,
    pub enforce_webp: bool,
    pub auto_avif: bool,
    pub enforce_avif: bool,
    pub auto_jxl: bool,
    pub enforce_jxl: bool,
    pub enable_client_hints: bool,
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_AUTO_WEBP.parse(env, &mut c.auto_webp),
            IMGPROXY_ENFORCE_WEBP.parse(env, &mut c.enforce_webp),
            IMGPROXY_AUTO_AVIF.parse(env, &mut c.auto_avif),
            IMGPROXY_ENFORCE_AVIF.parse(env, &mut c.enforce_avif),
            IMGPROXY_AUTO_JXL.parse(env, &mut c.auto_jxl),
            IMGPROXY_ENFORCE_JXL.parse(env, &mut c.enforce_jxl),
            IMGPROXY_ENABLE_CLIENT_HINTS.parse(env, &mut c.enable_client_hints),
        ])?;

        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(value: &str) -> Result<Config> {
        Config::load_from_env(&Env::from_pairs([("IMGPROXY_ENABLE_CLIENT_HINTS", value)]))
    }

    #[test]
    fn enable_client_hints_parsed_true() {
        assert!(load("true").unwrap().enable_client_hints);
    }

    #[test]
    fn enable_client_hints_parsed_false_by_default() {
        let config = Config::load_from_env(&Env::default()).unwrap();
        assert!(!config.enable_client_hints);
    }

    #[test]
    fn enable_client_hints_parsed_invalid_value() {
        assert!(load("not-a-bool").is_err());
    }
}
