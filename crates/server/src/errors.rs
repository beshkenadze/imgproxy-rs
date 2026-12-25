use std::error::Error as StdError;
use std::fmt;
use std::time::Duration;

use imgproxy_base::errctx;
use imgproxy_logger::format_duration;

use crate::context::{ContextError, is_canceled, is_deadline_exceeded};

pub(crate) const ERR_CATEGORY_UNEXPECTED: &str = "unexpected";
const ERR_CATEGORY_TIMEOUT: &str = "timeout";
pub(crate) const ERR_CATEGORY_SECURITY: &str = "security";

/// The error of a route handler, with a category for monitoring. As in Go, it
/// is not an error by itself.
#[derive(Clone, Debug)]
pub struct Error {
    pub err: errctx::Error,
    pub category: &'static str,
}

impl Error {
    /// The category becomes "timeout" if the cause is a cancelled or expired
    /// context.
    pub fn new(err: impl Into<errctx::Error>, category: &'static str) -> Self {
        let err = err.into();
        let category = if is_deadline_exceeded(&err) || is_canceled(&err) {
            ERR_CATEGORY_TIMEOUT
        } else {
            category
        };

        Self { err, category }
    }
}

macro_rules! text_error {
    ($name:ident, $source:expr) => {
        #[derive(Debug)]
        pub struct $name(String);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl StdError for $name {
            fn source(&self) -> Option<&(dyn StdError + 'static)> {
                $source
            }
        }
    };
}

text_error!(RouteNotDefinedError, None);
text_error!(RequestCancelledError, Some(&ContextError::Canceled));
text_error!(RequestTimeoutError, Some(&ContextError::DeadlineExceeded));
text_error!(InvalidSecretError, None);

pub(crate) fn new_route_not_defined_error(path: &str) -> errctx::Error {
    errctx::Error::new(RouteNotDefinedError(format!(
        "Route for {path} is not defined"
    )))
    .with_status_code(404)
    .with_public_message("Not found")
    .with_should_report(false)
}

pub(crate) fn new_request_cancelled_error(after: Duration) -> errctx::Error {
    errctx::Error::new(RequestCancelledError(format!(
        "Request was cancelled after {}",
        format_duration(after)
    )))
    .with_status_code(499)
    .with_public_message("Cancelled")
    .with_should_report(false)
}

pub(crate) fn new_request_timeout_error(after: Duration) -> errctx::Error {
    errctx::Error::new(RequestTimeoutError(format!(
        "Request was timed out after {}",
        format_duration(after)
    )))
    .with_status_code(503)
    .with_public_message("Timeout")
    .with_should_report(false)
}

pub(crate) fn new_invalid_secret_error() -> errctx::Error {
    errctx::Error::new(InvalidSecretError("Invalid secret".to_owned()))
        .with_status_code(403)
        .with_public_message("Forbidden")
        .with_should_report(false)
}
