use std::fmt;

use imgproxy_base::errctx::Error;

#[derive(Debug)]
pub struct IptcError(String);

impl fmt::Display for IptcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IptcError {}

pub(crate) fn iptc_error(msg: impl Into<String>) -> Error {
    Error::new(IptcError(msg.into()))
        .with_status_code(422)
        .with_public_message("Invalid IPTC data")
        .with_should_report(false)
}
