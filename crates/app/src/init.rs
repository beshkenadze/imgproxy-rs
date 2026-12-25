use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_logger as logger;
use imgproxy_vips as vips;

/// Performs the global initialization, once per process: completes `env` with
/// the configured sources and starts the logger and libvips.
pub fn init(env: &mut Env) -> Result<()> {
    imgproxy_env::load(env)?;

    // As early as possible, to log the further steps.
    logger::init(logger::Config::load_from_env(env)?)?;

    // Go sets GOMAXPROCS from the CPU quota here. The standard library and
    // tokio respect the quota by themselves.

    vips::init(vips::Config::load_from_env(env)?, env)
}

/// Performs the global cleanup. Drop the [`Imgproxy`](crate::Imgproxy) first.
pub fn shutdown() {
    vips::shutdown();
}
