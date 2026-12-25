//! Port of the Go `logger/gliblog` package. It is here because it needs
//! `unsafe`.

use std::ffi::{CStr, c_char, c_void};
use std::panic::catch_unwind;
use std::ptr;

use crate::ffi;

const LEVELS: ffi::GLogLevelFlags = ffi::G_LOG_FLAG_RECURSION
    | ffi::G_LOG_FLAG_FATAL
    | ffi::G_LOG_LEVEL_ERROR
    | ffi::G_LOG_LEVEL_CRITICAL
    | ffi::G_LOG_LEVEL_WARNING;

/// Sends the glib messages without a domain and those of libvips to `tracing`.
pub(crate) fn install() {
    for domain in [ptr::null(), c"VIPS".as_ptr()] {
        // SAFETY: glib copies the domain and the handler uses no user data.
        unsafe { ffi::g_log_set_handler(domain, LEVELS, Some(log_handler), ptr::null_mut()) };
    }
}

/// # Safety
///
/// `s` must be null or a NUL-terminated string.
unsafe fn to_string(s: *const c_char) -> String {
    if s.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
}

/// # Safety
///
/// `domain` and `message` must be null or NUL-terminated strings.
unsafe extern "C" fn log_handler(
    domain: *const c_char,
    level: ffi::GLogLevelFlags,
    message: *const c_char,
    _user_data: *mut c_void,
) {
    // SAFETY: guaranteed by the caller.
    let (mut domain, text) = unsafe { (to_string(domain), to_string(message)) };
    if domain.is_empty() {
        domain = "GLib".into();
    }

    // A panic in the subscriber must not unwind into glib, and there is nowhere
    // left to report it.
    let _ = catch_unwind(|| {
        if level == ffi::G_LOG_LEVEL_WARNING {
            tracing::warn!(source = domain, "{text}");
        } else {
            tracing::error!(source = domain, "{text}");
        }
    });
}

#[cfg(test)]
mod tests {
    use std::fmt::{self, Write as _};
    use std::sync::{Arc, Mutex};

    use tracing::field::{Field, Visit};
    use tracing::span;

    use super::*;

    /// Records every event as `LEVEL name=value ...`.
    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<String>>>);

    struct Line(String);

    impl Visit for Line {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            write!(self.0, " {field}={value:?}").unwrap();
        }
    }

    impl tracing::Subscriber for Recorder {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut line = Line(event.metadata().level().to_string());
            event.record(&mut line);
            assert!(!line.0.contains("panic"), "test panic in a subscriber");
            self.0.lock().unwrap().push(line.0);
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    #[test]
    fn glib_messages_become_events() {
        install();

        let recorder = Recorder::default();
        tracing::subscriber::with_default(recorder.clone(), || {
            let log = |domain: *const c_char, level, text: &CStr| {
                // SAFETY: the format takes one string argument.
                unsafe { ffi::g_log(domain, level, c"%s".as_ptr(), text.as_ptr()) }
            };
            log(c"VIPS".as_ptr(), ffi::G_LOG_LEVEL_WARNING, c" 100% odd ");
            log(c"VIPS".as_ptr(), ffi::G_LOG_LEVEL_WARNING, c"panic");
            log(c"VIPS".as_ptr(), ffi::G_LOG_LEVEL_CRITICAL, c"bad");
            log(ptr::null(), ffi::G_LOG_LEVEL_WARNING, c"no domain");
            // Below the handled levels.
            log(c"VIPS".as_ptr(), ffi::G_LOG_LEVEL_DEBUG, c"debug");

            // SAFETY: the strings are NUL-terminated or null.
            unsafe {
                let recursive = ffi::G_LOG_LEVEL_WARNING | ffi::G_LOG_FLAG_RECURSION;
                log_handler(c"".as_ptr(), recursive, ptr::null(), ptr::null_mut());
            }
        });

        assert_eq!(
            *recorder.0.lock().unwrap(),
            [
                "WARN message= 100% odd  source=\"VIPS\"",
                "ERROR message=bad source=\"VIPS\"",
                "WARN message=no domain source=\"GLib\"",
                "ERROR message= source=\"GLib\"",
            ]
        );
    }
}
