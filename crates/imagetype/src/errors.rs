use std::error::Error as StdError;
use std::fmt;

use imgproxy_base::errctx::Error;

/// Reading the source failed before a detector could tell the type.
///
/// As in Go, the context of the wrapped error (its status code and so on) is
/// not inherited; the error itself is available through `source()`.
#[derive(Debug)]
pub struct TypeDetectionError(Error);

impl fmt::Display for TypeDetectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl StdError for TypeDetectionError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.0.inner())
    }
}

/// No detector recognised the data.
#[derive(Debug)]
pub struct UnknownFormatError;

impl fmt::Display for UnknownFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Source image type not supported")
    }
}

impl StdError for UnknownFormatError {}

pub(crate) fn type_detection_error(err: Error) -> Error {
    Error::new(TypeDetectionError(err))
        .with_prefix("failed to detect image type")
        .with_status_code(422)
        .with_public_message("Failed to detect source image type")
        .with_should_report(false)
}

pub(crate) fn unknown_format_error() -> Error {
    Error::new(UnknownFormatError)
        .with_status_code(422)
        .with_public_message("Invalid source image")
        .with_should_report(false)
}
