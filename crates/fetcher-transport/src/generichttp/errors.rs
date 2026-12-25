use std::error::Error as StdError;
use std::fmt;

use imgproxy_base::errctx::Error;

/// The address of the source is not allowed by the configuration.
#[derive(Clone, Debug)]
pub struct SourceAddressError(String);

impl fmt::Display for SourceAddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for SourceAddressError {}

pub(super) fn new_source_address_error(msg: String) -> Error {
    SourceAddressError(msg).into_error()
}

impl SourceAddressError {
    /// Adds the context that Go keeps inside of the error itself.
    pub fn into_error(self) -> Error {
        Error::new(self)
            .with_status_code(404)
            .with_public_message("Invalid source URL")
            .with_should_report(false)
    }
}

/// An error of the HTTP client. The message has the causes but not the URL,
/// which can contain secrets.
#[derive(Debug)]
pub(super) struct TransportError(pub(super) reqwest::Error);

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The message of the client error itself only adds the URL.
        match self.0.source() {
            Some(source) => f.write_str(&super::join_chain(source)),
            None => self.0.fmt(f),
        }
    }
}

impl StdError for TransportError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.0)
    }
}
