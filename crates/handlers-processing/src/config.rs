use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static IMGPROXY_REPORT_DOWNLOADING_ERRORS: env::Bool =
    env::bool("IMGPROXY_REPORT_DOWNLOADING_ERRORS");
static IMGPROXY_REPORT_IO_ERRORS: env::Bool = env::bool("IMGPROXY_REPORT_IO_ERRORS");
static IMGPROXY_FALLBACK_IMAGE_HTTP_CODE: env::Int = env::int("IMGPROXY_FALLBACK_IMAGE_HTTP_CODE");
static IMGPROXY_ENABLE_DEBUG_HEADERS: env::Bool = env::bool("IMGPROXY_ENABLE_DEBUG_HEADERS");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub report_downloading_errors: bool,
    pub report_io_errors: bool,
    /// The status of a response with the fallback image. 0 keeps the status of
    /// the error.
    pub fallback_image_http_code: i64,
    pub enable_debug_headers: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            report_downloading_errors: true,
            report_io_errors: false,
            fallback_image_http_code: 200,
            enable_debug_headers: false,
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_REPORT_DOWNLOADING_ERRORS.parse(env, &mut c.report_downloading_errors),
            IMGPROXY_REPORT_IO_ERRORS.parse(env, &mut c.report_io_errors),
            IMGPROXY_FALLBACK_IMAGE_HTTP_CODE.parse(env, &mut c.fallback_image_http_code),
            IMGPROXY_ENABLE_DEBUG_HEADERS.parse(env, &mut c.enable_debug_headers),
        ])?;

        Ok(c)
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        if self.fallback_image_http_code != 0
            && !(100..=599).contains(&self.fallback_image_http_code)
        {
            return Err(IMGPROXY_FALLBACK_IMAGE_HTTP_CODE.errorf("invalid"));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_and_validate() {
        let env = Env::from_pairs([
            ("IMGPROXY_REPORT_DOWNLOADING_ERRORS", "false"),
            ("IMGPROXY_REPORT_IO_ERRORS", "true"),
            ("IMGPROXY_FALLBACK_IMAGE_HTTP_CODE", "0"),
            ("IMGPROXY_ENABLE_DEBUG_HEADERS", "true"),
        ]);
        let c = Config::load_from_env(&env).unwrap();

        assert_eq!(
            c,
            Config {
                report_downloading_errors: false,
                report_io_errors: true,
                fallback_image_http_code: 0,
                enable_debug_headers: true,
            }
        );
        c.validate(&env).unwrap();

        for code in ["99", "600", "-1"] {
            let env = Env::from_pairs([("IMGPROXY_FALLBACK_IMAGE_HTTP_CODE", code)]);
            let c = Config::load_from_env(&env).unwrap();
            assert!(c.validate(&env).is_err(), "{code}");
        }
    }
}
