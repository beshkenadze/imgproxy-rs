use std::fmt;

use imgproxy_base::errctx::Error;
use imgproxy_imagetype::Type;

#[derive(Debug)]
pub struct SaveFormatError(String);

impl fmt::Display for SaveFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SaveFormatError {}

pub(crate) fn new_save_format_error(format: Type) -> Error {
    Error::new(SaveFormatError(format!(
        "Can't save {format}, probably not supported by your libvips"
    )))
    .with_status_code(422)
    .with_public_message("Invalid URL")
    .with_should_report(false)
}
