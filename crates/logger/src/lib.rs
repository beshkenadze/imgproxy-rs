//! Port of the Go `logger` package: one handler, four output formats, hooks.
//!
//! Log static lines with `tracing` macros and lines with dynamic attributes
//! with [`log`]. Both give the same record to the same [`Handler`].
//! `tracing` events reach it only after [`init`]; [`log`] works before that
//! too, with the default configuration.

mod buffer;
mod config;
mod formatter;
mod handler;
mod layer;
mod record;
mod syslog;
#[cfg(test)]
mod test_util;
#[cfg(test)]
mod tests;
mod text;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use tracing::subscriber::SetGlobalDefaultError;
use tracing_subscriber::layer::SubscriberExt;

pub use config::{Config, Format};
pub use handler::{GroupStep, Handler, Hook, process_groups};
pub use layer::TracingLayer;
pub use record::{Attr, Level, Record, Value};
pub use text::format_duration;

static HANDLER: LazyLock<RwLock<Arc<Handler>>> =
    LazyLock::new(|| RwLock::new(Arc::new(Handler::new(std::io::stdout(), Config::default()))));
static MUTED: AtomicBool = AtomicBool::new(false);

fn global_handler() -> Arc<Handler> {
    Arc::clone(&HANDLER.read().unwrap_or_else(PoisonError::into_inner))
}

/// The global handler, unless the logger is muted.
fn current() -> Option<Arc<Handler>> {
    (!MUTED.load(Ordering::Relaxed)).then(global_handler)
}

/// Creates the global handler, which writes to stdout, and sends `tracing`
/// events to it. Fails if another `tracing` subscriber is already installed.
pub fn init(config: Config) -> Result<()> {
    static SUBSCRIBER: OnceLock<Result<(), SetGlobalDefaultError>> = OnceLock::new();

    config.validate()?;
    let syslog_config = config.syslog.clone();

    *HANDLER.write().unwrap_or_else(PoisonError::into_inner) =
        Arc::new(Handler::new(std::io::stdout(), config));
    unmute();

    SUBSCRIBER
        .get_or_init(|| {
            tracing::subscriber::set_global_default(
                tracing_subscriber::registry().with(TracingLayer::global()),
            )
        })
        .as_ref()
        .map_err(|err| Error::text(format!("unable to install the logger: {err}")))?;

    if let Some(hook) = syslog::new_hook(&syslog_config)? {
        add_hook(Arc::new(hook));
    }
    Ok(())
}

/// Writes one record through the configured handler (Go `slog.LogAttrs`).
pub fn log(level: Level, msg: impl Into<String>, attrs: Vec<Attr>) {
    if let Some(handler) = current() {
        handler.log(level, msg, attrs);
    }
}

/// Adds a hook to the global handler.
pub fn add_hook(hook: Arc<dyn Hook>) {
    global_handler().add_hook(hook);
}

/// The minimum level of the global handler.
pub fn level() -> Level {
    global_handler().level()
}

/// Logs a critical message and exits the process with the code 1.
pub fn fatal(msg: impl Into<String>, attrs: Vec<Attr>) -> ! {
    log(Level::Critical, msg, attrs);
    std::process::exit(1)
}

/// Logs a deprecation warning. If `IMGPROXY_FAIL_ON_DEPRECATION` is truthy,
/// logs it as a critical message and exits the process.
pub fn deprecated(env: &Env, deprecation: &str, replacement: &str, additional: &[&str]) {
    let msg = deprecation_message(deprecation, replacement, additional);

    let mut should_fail = false;
    // Go ignores a value that does not parse.
    let _ = config::IMGPROXY_FAIL_ON_DEPRECATION.parse(env, &mut should_fail);

    if should_fail {
        fatal(msg, Vec::new());
    }
    log(Level::Warn, msg, Vec::new());
}

fn deprecation_message(deprecation: &str, replacement: &str, additional: &[&str]) -> String {
    let mut msg = format!("{deprecation} is deprecated, use {replacement} instead");
    if !additional.is_empty() {
        msg.push_str(". ");
        msg.push_str(&additional.join(". "));
    }
    msg
}

/// Discards all log output until [`unmute`].
pub fn mute() {
    MUTED.store(true, Ordering::Relaxed);
}

/// Restores the output after [`mute`].
pub fn unmute() {
    MUTED.store(false, Ordering::Relaxed);
}
