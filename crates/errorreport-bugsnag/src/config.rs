use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static IMGPROXY_BUGSNAG_KEY: env::String = env::string("IMGPROXY_BUGSNAG_KEY");
static IMGPROXY_BUGSNAG_STAGE: env::String = env::string("IMGPROXY_BUGSNAG_STAGE");

const NOTIFY_ENDPOINT: &str = "https://notify.bugsnag.com";

/// For the keys that start with [`SECONDARY_KEY_PREFIX`].
const SECONDARY_NOTIFY_ENDPOINT: &str = "https://notify.bugsnag.smartbear.com";
const SECONDARY_KEY_PREFIX: &str = "00000";

#[derive(Clone, Debug)]
pub struct Config {
    /// The reporter is disabled if it is empty.
    pub key: String,
    pub stage: String,

    /// Replaces the endpoint of Bugsnag, for tests. No variable sets it.
    pub endpoint: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            key: String::new(),
            stage: "production".to_owned(),
            endpoint: None,
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_BUGSNAG_KEY.parse(env, &mut c.key),
            IMGPROXY_BUGSNAG_STAGE.parse(env, &mut c.stage),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }

    pub(crate) fn notify_endpoint(&self) -> String {
        let default = if self.key.starts_with(SECONDARY_KEY_PREFIX) {
            SECONDARY_NOTIFY_ENDPOINT
        } else {
            NOTIFY_ENDPOINT
        };
        self.endpoint.clone().unwrap_or_else(|| default.to_owned())
    }
}
