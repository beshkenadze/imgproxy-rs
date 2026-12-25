use imgproxy_base::VERSION;
use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_fetcher_transport as transport;
use time::Duration;

static IMGPROXY_USER_AGENT: env::String = env::string("IMGPROXY_USER_AGENT");
static IMGPROXY_DOWNLOAD_TIMEOUT: env::Duration = env::duration("IMGPROXY_DOWNLOAD_TIMEOUT");
static IMGPROXY_MAX_REDIRECTS: env::Int = env::int("IMGPROXY_MAX_REDIRECTS");

#[derive(Clone)]
pub struct Config {
    pub user_agent: String,
    pub download_timeout: Duration,
    pub max_redirects: i64,
    pub transport: transport::Config,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            user_agent: format!("imgproxy/{VERSION}"),
            download_timeout: Duration::seconds(5),
            max_redirects: 10,
            transport: transport::Config::default(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            transport::Config::load_from_env(env).map(|transport| c.transport = transport),
            IMGPROXY_USER_AGENT.parse(env, &mut c.user_agent),
            IMGPROXY_DOWNLOAD_TIMEOUT.parse(env, &mut c.download_timeout),
            IMGPROXY_MAX_REDIRECTS.parse(env, &mut c.max_redirects),
        ])?;

        c.user_agent = c.user_agent.replace("%current_version", VERSION);

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        if self.user_agent.is_empty() {
            return Err(IMGPROXY_USER_AGENT.error_empty());
        }

        if !self.download_timeout.is_positive() {
            return Err(IMGPROXY_DOWNLOAD_TIMEOUT.error_zero_or_negative());
        }

        if self.max_redirects < 0 {
            return Err(IMGPROXY_MAX_REDIRECTS.error_negative());
        }

        Ok(())
    }
}
