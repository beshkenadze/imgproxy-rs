use std::error::Error as StdError;
use std::fmt;

use imgproxy_base::errctx::Error;
use imgproxy_imagetype::Type;

pub const ERR_CATEGORY_TIMEOUT: &str = "timeout";
pub const ERR_CATEGORY_IMAGE_DATA_SIZE: &str = "image_data_size";
pub const ERR_CATEGORY_PATH_PARSING: &str = "path_parsing";
pub const ERR_CATEGORY_SECURITY: &str = "security";
pub const ERR_CATEGORY_QUEUE: &str = "queue";
pub const ERR_CATEGORY_DOWNLOAD: &str = "download";
pub const ERR_CATEGORY_PROCESSING: &str = "processing";
pub const ERR_CATEGORY_IO: &str = "IO";
pub const ERR_CATEGORY_CONFIG: &str = "config(tmp)";

const DEFAULT_DOCS_URL: &str = "https://docs.imgproxy.net/usage/processing";
const FORMATS_DOCS_URL: &str = "https://docs.imgproxy.net/image_formats_support";

/// Hides the context of the error that it wraps, as in Go.
#[derive(Clone, Debug)]
pub struct ResponseWriteError(Error);

impl fmt::Display for ResponseWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl StdError for ResponseWriteError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.0.inner())
    }
}

#[derive(Clone, Debug)]
pub struct InvalidUrlError(String);

impl fmt::Display for InvalidUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for InvalidUrlError {}

pub fn new_response_write_error(cause: impl Into<Error>) -> Error {
    Error::new(ResponseWriteError(cause.into()))
        .with_prefix("failed to write response")
        .with_public_message("Failed to write response")
}

fn new_invalid_url_error(docs_url: &str, status: u16, msg: String) -> Error {
    Error::new(InvalidUrlError(msg))
        .with_status_code(status)
        .with_public_message("Invalid URL")
        .with_should_report(false)
        .with_docs_url(docs_url)
}

pub fn new_invalid_path_error(path: &str) -> Error {
    new_invalid_url_error(DEFAULT_DOCS_URL, 404, format!("Invalid path: {path}"))
}

/// The format of the resulting image is not supported.
pub fn new_cant_save_error(format: Type) -> Error {
    new_invalid_url_error(
        FORMATS_DOCS_URL,
        422,
        format!("Resulting image format is not supported: {format}"),
    )
}

/// The format of the source image is not supported.
pub fn new_cant_load_error(format: Type) -> Error {
    new_invalid_url_error(
        FORMATS_DOCS_URL,
        422,
        format!("Source image format is not supported: {format}"),
    )
}

#[cfg(test)]
mod tests {
    use imgproxy_responsewriter::WriteError;

    use super::*;

    #[test]
    fn response_write_error() {
        let err = new_response_write_error(WriteError::Closed);

        assert_eq!(
            err.to_string(),
            "failed to write response: write: broken pipe"
        );
        assert_eq!(err.status_code(), 500);
        assert_eq!(err.public_message(), "Failed to write response");
        assert!(err.should_report());
        assert_eq!(err.downcast_ref::<WriteError>(), Some(&WriteError::Closed));
    }

    #[test]
    fn invalid_url_errors() {
        for (err, msg, status, docs_url) in [
            (
                new_invalid_path_error("a/b"),
                "Invalid path: a/b",
                404,
                DEFAULT_DOCS_URL,
            ),
            (
                new_cant_save_error(Type::Png),
                "Resulting image format is not supported: png",
                422,
                FORMATS_DOCS_URL,
            ),
            (
                new_cant_load_error(Type::Png),
                "Source image format is not supported: png",
                422,
                FORMATS_DOCS_URL,
            ),
        ] {
            assert!(err.is::<InvalidUrlError>());
            assert_eq!(err.to_string(), msg);
            assert_eq!(err.status_code(), status);
            assert_eq!(err.public_message(), "Invalid URL");
            assert!(!err.should_report());
            assert_eq!(err.docs_url(), docs_url);
        }
    }
}
