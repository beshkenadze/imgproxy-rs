use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;

use crate::config::{self, Config};
use crate::errors::{last_error, new_vips_error};
use crate::{ffi, gbool, glib_log};

const RUNNING: usize = 1 << (usize::BITS - 1);

/// The `RUNNING` bit plus the number of live [`Token`]s.
static STATE: AtomicUsize = AtomicUsize::new(0);

/// Proof that libvips is running. Every loaded or encoded image holds one, and
/// [`shutdown`] does nothing while any exists: `vips_shutdown` frees the thread
/// pool that images need.
pub(crate) struct Token(());

impl Token {
    pub(crate) fn acquire() -> Option<Self> {
        STATE
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & RUNNING != 0).then_some(state + 1)
            })
            .ok()
            .map(|_| Self(()))
    }

    pub(crate) fn require() -> Result<Self> {
        Self::acquire().ok_or_else(|| new_vips_error("vips is not running"))
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        STATE.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The libvips-wide settings. libvips reads them without a lock.
#[derive(Clone, Copy, PartialEq)]
struct Settings {
    concurrency: usize,
    leak_check: bool,
    cache_trace: bool,
}

impl Settings {
    /// # Safety
    ///
    /// libvips must be initialised, and `RUNNING` must not be set: no other
    /// thread uses libvips then.
    unsafe fn apply(self) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            // The processing pipeline gets no profit from the cache, and the
            // enabled cache can cause SIGSEGV on musl-based systems.
            ffi::vips_cache_set_max_mem(0);
            ffi::vips_cache_set_max(0);

            ffi::vips_concurrency_set(self.concurrency as _);

            ffi::vips_leak_set(gbool(self.leak_check));
            ffi::vips_cache_set_trace(gbool(self.cache_trace));
        }
    }
}

enum Phase {
    NotStarted,
    Started(Settings),
    /// Shut down, or failed to start.
    Stopped,
}

/// Held for the whole of [`init`] and [`shutdown`]; only they change `RUNNING`.
static PHASE: Mutex<Phase> = Mutex::new(Phase::NotStarted);

/// Validates and installs `config`, and starts libvips on the first call.
///
/// A later call installs a new `config`. If that changes the leak check, the
/// cache trace or the concurrency, it fails while any [`crate::Image`] or
/// [`crate::EncodedImage`] is alive.
pub fn init(config: Config, env: &Env) -> Result<()> {
    config.validate(env)?;

    let settings = Settings {
        // AWS Lambda processes one request at a time, so use all the CPU cores.
        concurrency: match env.get("AWS_LAMBDA_FUNCTION_NAME") {
            Some(name) if !name.is_empty() => {
                thread::available_parallelism().map_or(1, |n| n.get())
            }
            _ => 1,
        },
        leak_check: config.leak_check,
        cache_trace: config.cache_trace,
    };

    let mut phase = PHASE.lock().unwrap_or_else(PoisonError::into_inner);

    match *phase {
        Phase::NotStarted => {
            glib_log::install();

            // SAFETY: `PHASE` is locked and `RUNNING` is not set, so nothing
            // else uses libvips.
            unsafe {
                if ffi::vips_initialize() != 0 {
                    ffi::vips_shutdown();
                    *phase = Phase::Stopped;
                    return Err(new_vips_error("unable to start vips!"));
                }
                settings.apply();
            }
        }
        Phase::Started(current) if current == settings => {}
        Phase::Started(_) => {
            STATE
                .compare_exchange(RUNNING, 0, Ordering::AcqRel, Ordering::Acquire)
                .map_err(|_| new_vips_error("can't change the vips settings: vips is in use"))?;

            // SAFETY: libvips is initialised and `RUNNING` was just cleared
            // with no token alive.
            unsafe { settings.apply() };
        }
        Phase::Stopped => return Err(new_vips_error("unable to start vips!")),
    }

    config::set_global(config);
    *phase = Phase::Started(settings);
    STATE.fetch_or(RUNNING, Ordering::AcqRel);

    Ok(())
}

/// Stops libvips for good. Drop every [`crate::Image`] and
/// [`crate::EncodedImage`] first: while any is alive this only logs a warning.
pub fn shutdown() {
    let mut phase = PHASE.lock().unwrap_or_else(PoisonError::into_inner);

    match STATE.compare_exchange(RUNNING, 0, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            *phase = Phase::Stopped;
            // SAFETY: libvips is running and no image or libvips call is alive;
            // the cleared bit stops new ones.
            unsafe { ffi::vips_shutdown() }
        }
        Err(0) => {}
        Err(state) => {
            drop(phase);
            tracing::warn!(in_use = state & !RUNNING, "Can't shut down vips: in use");
        }
    }
}

/// Go `context.DeadlineExceeded`.
#[derive(Debug)]
pub struct DeadlineExceeded;

impl fmt::Display for DeadlineExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("context deadline exceeded")
    }
}

impl std::error::Error for DeadlineExceeded {}

/// Checks on a separate thread that libvips can process an image. Blocks for
/// up to 5 seconds.
pub fn health() -> Result<()> {
    let token = Token::require()?;
    let (done, result) = mpsc::sync_channel(1);

    thread::Builder::new()
        .name("vips-health".into())
        .spawn(move || {
            let res = {
                let _token = token;
                let _cleanup = CleanupGuard::new();

                // SAFETY: libvips is running while the token exists.
                let res = unsafe { ffi::vips_health() };
                if res == 0 { Ok(()) } else { Err(last_error()) }
            };
            // Sent after the token is released, so that a shutdown right
            // after a health check finds libvips unused. The receiver is
            // gone after the timeout.
            let _ = done.send(res);
        })?;

    match result.recv_timeout(Duration::from_secs(5)) {
        Ok(res) => res,
        Err(RecvTimeoutError::Timeout) => Err(Error::new(DeadlineExceeded)),
        Err(RecvTimeoutError::Disconnected) => Err(new_vips_error("vips health check panicked")),
    }
}

/// Clears the process-wide error buffer and frees the libvips data of the
/// current thread.
pub fn cleanup() {
    if let Some(_token) = Token::acquire() {
        // SAFETY: libvips is running while the token exists.
        unsafe { ffi::vips_cleanup() }
    }
}

/// Go `defer vips.Cleanup()`: calls [`cleanup`] on drop, on the same thread.
#[must_use]
pub struct CleanupGuard(PhantomData<*mut ()>);

impl CleanupGuard {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(PhantomData)
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        cleanup();
    }
}

pub fn gif_resolution_limit() -> i64 {
    // SAFETY: the function returns a constant.
    unsafe { ffi::gif_resolution_limit().into() }
}
