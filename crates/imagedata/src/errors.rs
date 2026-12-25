use std::error::Error as StdError;
use std::fmt;

use imgproxy_base::errctx::Error;
use imgproxy_fetcher::wrap_error;

#[derive(Debug)]
pub struct FileSizeError;

impl fmt::Display for FileSizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Source image file is too big")
    }
}

impl StdError for FileSizeError {}

pub(crate) fn new_file_size_error() -> Error {
    Error::new(FileSizeError)
        .with_status_code(422)
        .with_public_message("Invalid source image")
        .with_should_report(false)
}

pub(crate) fn wrap_download_error(err: impl Into<Error>, desc: &str) -> Error {
    wrap_error(err).with_prefix(format!("can't download {desc}"))
}
