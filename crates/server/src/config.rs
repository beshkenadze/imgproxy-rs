use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_responsewriter as responsewriter;
use time::Duration;

static NETWORKS: [(&str, &str); 5] = [
    ("tcp", "tcp"),
    ("tcp4", "tcp4"),
    ("tcp6", "tcp6"),
    ("unix", "unix"),
    ("unixpacket", "unixpacket"),
];

static PORT: env::Int = env::int("PORT");
static IMGPROXY_NETWORK: env::Enum<&str> = env::enum_("IMGPROXY_NETWORK", &NETWORKS);
static IMGPROXY_BIND: env::String = env::string("IMGPROXY_BIND").with_format("bind:port");
static IMGPROXY_PATH_PREFIX: env::String = env::string("IMGPROXY_PATH_PREFIX");
static IMGPROXY_MAX_CLIENTS: env::Int = env::int("IMGPROXY_MAX_CLIENTS");
static IMGPROXY_TIMEOUT: env::Duration = env::duration("IMGPROXY_TIMEOUT");
static IMGPROXY_READ_REQUEST_TIMEOUT: env::Duration =
    env::duration("IMGPROXY_READ_REQUEST_TIMEOUT");
static IMGPROXY_KEEP_ALIVE_TIMEOUT: env::Duration = env::duration("IMGPROXY_KEEP_ALIVE_TIMEOUT");
static IMGPROXY_GRACEFUL_STOP_TIMEOUT: env::Duration =
    env::duration("IMGPROXY_GRACEFUL_STOP_TIMEOUT");
static IMGPROXY_ALLOW_ORIGIN: env::String = env::string("IMGPROXY_ALLOW_ORIGIN");
static IMGPROXY_SECRET: env::String = env::string("IMGPROXY_SECRET");
static IMGPROXY_DEVELOPMENT_ERRORS_MODE: env::Bool = env::bool("IMGPROXY_DEVELOPMENT_ERRORS_MODE");
static IMGPROXY_SO_REUSEPORT: env::Bool = env::bool("IMGPROXY_SO_REUSEPORT");
static IMGPROXY_HEALTH_CHECK_PATH: env::String = env::string("IMGPROXY_HEALTH_CHECK_PATH");
static IMGPROXY_FREE_MEMORY_INTERVAL: env::Duration =
    env::duration("IMGPROXY_FREE_MEMORY_INTERVAL");
static IMGPROXY_LOG_MEM_STATS: env::Bool = env::bool("IMGPROXY_LOG_MEM_STATS");

/// HTTP server config.
#[derive(Clone, Debug)]
pub struct Config {
    /// `tcp`, `tcp4`, `tcp6`, `unix` or `unixpacket`.
    pub network: &'static str,
    pub bind: String,
    pub path_prefix: String,
    /// Maximum number of concurrent connections, 0 for no limit.
    pub max_clients: i64,
    pub request_timeout: Duration,
    pub read_request_timeout: Duration,
    /// 0 disables keep-alive.
    pub keep_alive_timeout: Duration,
    pub graceful_stop_timeout: Duration,
    pub cors_allow_origin: String,
    pub secret: String,
    /// Respond with detailed errors.
    pub development_errors_mode: bool,
    pub socket_reuse_port: bool,
    pub health_check_path: String,

    pub response_writer: responsewriter::Config,

    pub free_memory_interval: Duration,
    pub log_mem_stats: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            network: "tcp",
            bind: ":8080".to_owned(),
            path_prefix: String::new(),
            max_clients: 2048,
            request_timeout: Duration::seconds(10),
            read_request_timeout: Duration::seconds(10),
            keep_alive_timeout: Duration::seconds(10),
            graceful_stop_timeout: Duration::seconds(20),
            cors_allow_origin: String::new(),
            secret: String::new(),
            development_errors_mode: false,
            socket_reuse_port: false,
            health_check_path: String::new(),
            response_writer: responsewriter::Config::default(),
            free_memory_interval: Duration::seconds(10),
            log_mem_stats: false,
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        let rw_result = responsewriter::Config::load_from_env(env).map(|rw| c.response_writer = rw);

        let mut port = -1;
        let mut bind = String::new();

        // The default of the graceful stop timeout depends on the final
        // request timeout.
        let timeout_result = IMGPROXY_TIMEOUT.parse(env, &mut c.request_timeout);
        c.graceful_stop_timeout = c.request_timeout.saturating_mul(2);

        env::join([
            rw_result,
            timeout_result,
            PORT.parse(env, &mut port),
            IMGPROXY_BIND.parse(env, &mut bind),
            IMGPROXY_NETWORK.parse(env, &mut c.network),
            IMGPROXY_PATH_PREFIX.parse(env, &mut c.path_prefix),
            IMGPROXY_MAX_CLIENTS.parse(env, &mut c.max_clients),
            IMGPROXY_READ_REQUEST_TIMEOUT.parse(env, &mut c.read_request_timeout),
            IMGPROXY_KEEP_ALIVE_TIMEOUT.parse(env, &mut c.keep_alive_timeout),
            IMGPROXY_GRACEFUL_STOP_TIMEOUT.parse(env, &mut c.graceful_stop_timeout),
            IMGPROXY_ALLOW_ORIGIN.parse(env, &mut c.cors_allow_origin),
            IMGPROXY_SECRET.parse(env, &mut c.secret),
            IMGPROXY_DEVELOPMENT_ERRORS_MODE.parse(env, &mut c.development_errors_mode),
            IMGPROXY_SO_REUSEPORT.parse(env, &mut c.socket_reuse_port),
            IMGPROXY_HEALTH_CHECK_PATH.parse(env, &mut c.health_check_path),
            IMGPROXY_FREE_MEMORY_INTERVAL.parse(env, &mut c.free_memory_interval),
            IMGPROXY_LOG_MEM_STATS.parse(env, &mut c.log_mem_stats),
        ])?;

        if !bind.is_empty() {
            c.bind = bind;
        } else if port > -1 {
            c.bind = format!(":{port}");
        }

        Ok(c)
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        if self.bind.is_empty() {
            return Err(IMGPROXY_BIND.error_empty());
        }

        if self.max_clients < 0 {
            return Err(IMGPROXY_MAX_CLIENTS.error_negative());
        }

        if self.request_timeout <= Duration::ZERO {
            return Err(IMGPROXY_TIMEOUT.error_zero_or_negative());
        }

        if self.read_request_timeout <= Duration::ZERO {
            return Err(IMGPROXY_READ_REQUEST_TIMEOUT.error_zero_or_negative());
        }

        if self.keep_alive_timeout < Duration::ZERO {
            return Err(IMGPROXY_KEEP_ALIVE_TIMEOUT.error_negative());
        }

        if self.graceful_stop_timeout < Duration::ZERO {
            return Err(IMGPROXY_GRACEFUL_STOP_TIMEOUT.error_negative());
        }

        if self.free_memory_interval <= Duration::ZERO {
            return Err(IMGPROXY_FREE_MEMORY_INTERVAL.error_zero_or_negative());
        }

        Ok(())
    }
}
