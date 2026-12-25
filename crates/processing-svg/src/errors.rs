use std::error::Error as StdError;
use std::fmt;

use imgproxy_base::errctx::Error;

/// The document cannot be parsed. As in Go, the context of the wrapped error
/// is not inherited.
#[derive(Debug)]
pub struct SanitizeError(Error);

impl fmt::Display for SanitizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl StdError for SanitizeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.0.inner())
    }
}

pub(crate) fn new_sanitize_error(err: impl Into<Error>) -> Error {
    Error::new(SanitizeError(err.into()))
        .with_status_code(422)
        .with_public_message("Broken or unsupported SVG image")
        .with_should_report(true)
}
