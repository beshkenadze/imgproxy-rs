use imgproxy_auximageprovider::StaticConfig;
use imgproxy_base::errctx::Result;
use imgproxy_clientfeatures as clientfeatures;
use imgproxy_conditionalheaders as conditionalheaders;
use imgproxy_cookies as cookies;
use imgproxy_env::{self as env, Env};
use imgproxy_errorreport as errorreport;
use imgproxy_fetcher as fetcher;
use imgproxy_handlers_processing as processing_handler;
use imgproxy_handlers_stream as stream_handler;
use imgproxy_monitoring as monitoring;
use imgproxy_options_parser as options_parser;
use imgproxy_processing as processing;
use imgproxy_security as security;
use imgproxy_server as server;
use imgproxy_workers as workers;

static IMGPROXY_PPROF_BIND: env::String = env::string("IMGPROXY_PPROF_BIND");

#[derive(Clone, Debug, Default)]
pub struct HandlerConfigs {
    pub processing: processing_handler::Config,
    pub stream: stream_handler::Config,
}

/// The configuration of an [`Imgproxy`](crate::Imgproxy) instance.
#[derive(Clone, Default)]
pub struct Config {
    pub workers: workers::Config,
    pub fallback_image: StaticConfig,
    pub watermark_image: StaticConfig,
    pub fetcher: fetcher::Config,
    pub client_features: clientfeatures::Config,
    pub handlers: HandlerConfigs,
    pub server: server::Config,
    pub security: security::Config,
    pub processing: processing::Config,
    pub options_parser: options_parser::Config,
    pub cookies: cookies::Config,
    pub monitoring: monitoring::Config,
    pub error_report: errorreport::Config,
    pub conditional_headers: conditionalheaders::Config,
}

impl Config {
    /// Fails with the first error, in the order of Go.
    pub fn load_from_env(env: &Env) -> Result<Self> {
        reject_pprof(env)?;

        Ok(Self {
            server: server::Config::load_from_env(env)?,
            fallback_image: StaticConfig::load_fallback_from_env(env),
            watermark_image: StaticConfig::load_watermark_from_env(env),
            workers: workers::Config::load_from_env(env)?,
            fetcher: fetcher::Config::load_from_env(env)?,
            client_features: clientfeatures::Config::load_from_env(env)?,
            handlers: HandlerConfigs {
                processing: processing_handler::Config::load_from_env(env)?,
                stream: stream_handler::Config::load_from_env(env)?,
            },
            security: security::Config::load_from_env(env)?,
            options_parser: options_parser::Config::load_from_env(env)?,
            processing: processing::Config::load_from_env(env)?,
            cookies: cookies::Config::load_from_env(env)?,
            monitoring: monitoring::Config::load_from_env(env)?,
            error_report: errorreport::Config::load_from_env(env)?,
            conditional_headers: conditionalheaders::Config::load_from_env(env)?,
        })
    }

    pub fn validate(&self) -> Result<()> {
        let prometheus = &self.monitoring.prometheus;
        if prometheus.enabled() && prometheus.bind == self.server.bind {
            return Err(monitoring::IMGPROXY_PROMETHEUS_BIND.errorf(format!(
                "should be different than IMGPROXY_BIND: {}",
                self.server.bind
            )));
        }

        Ok(())
    }
}

/// Go reads this variable only in a build with the `pprof` tag.
fn reject_pprof(env: &Env) -> Result<()> {
    let mut bind = String::new();
    IMGPROXY_PPROF_BIND.parse(env, &mut bind)?;

    if bind.is_empty() {
        Ok(())
    } else {
        Err(IMGPROXY_PPROF_BIND.errorf("pprof is not ported to imgproxy-rs"))
    }
}
