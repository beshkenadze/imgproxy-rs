use std::fmt;

use imgproxy_base::errctx::Error;

#[derive(Debug)]
pub struct TooManyRequestsError;

impl fmt::Display for TooManyRequestsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Too many requests")
    }
}

impl std::error::Error for TooManyRequestsError {}

pub(crate) fn new_too_many_requests_error() -> Error {
    Error::new(TooManyRequestsError)
        .with_status_code(429)
        .with_public_message("Too many requests")
        .with_should_report(false)
}
