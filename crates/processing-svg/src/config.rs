use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static IMGPROXY_SANITIZE_SVG: env::Bool = env::bool("IMGPROXY_SANITIZE_SVG");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub sanitize: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { sanitize: true }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();
        IMGPROXY_SANITIZE_SVG.parse(env, &mut c.sanitize)?;
        Ok(c)
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        Ok(())
    }
}
