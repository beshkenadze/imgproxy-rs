use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

static IMGPROXY_AIRBRAKE_PROJECT_ID: env::Int = env::int("IMGPROXY_AIRBRAKE_PROJECT_ID");
static IMGPROXY_AIRBRAKE_PROJECT_KEY: env::String = env::string("IMGPROXY_AIRBRAKE_PROJECT_KEY");
static IMGPROXY_AIRBRAKE_ENVIRONMENT: env::String = env::string("IMGPROXY_AIRBRAKE_ENVIRONMENT");

#[derive(Clone, Debug)]
pub struct Config {
    pub project_id: i64,
    /// The reporter is disabled if it is empty.
    pub project_key: String,
    pub env: String,

    /// The revision of the application (`SOURCE_VERSION`, set by Heroku).
    pub revision: String,

    // No variable sets the hosts; tests replace them.
    pub host: String,
    pub remote_config_host: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            project_id: 0,
            project_key: String::new(),
            env: "production".to_owned(),
            revision: String::new(),
            host: "https://api.airbrake.io".to_owned(),
            remote_config_host: "https://notifier-configs.airbrake.io".to_owned(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_AIRBRAKE_PROJECT_ID.parse(env, &mut c.project_id),
            IMGPROXY_AIRBRAKE_PROJECT_KEY.parse(env, &mut c.project_key),
            IMGPROXY_AIRBRAKE_ENVIRONMENT.parse(env, &mut c.env),
        ])?;

        env.get("SOURCE_VERSION")
            .unwrap_or_default()
            .clone_into(&mut c.revision);

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}
