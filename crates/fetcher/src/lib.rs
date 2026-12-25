//! Port of the Go `fetcher` package: downloads source images.
//!
//! [`Fetcher::build_request`] starts the download timeout; it covers the
//! reading of the response body too. The body gives errors as they are, without
//! the classification: pass them to [`wrap_error`], as Go does.

mod client;
mod config;
mod errors;
mod fetcher;
mod request;

pub use imgproxy_fetcher_transport::{Body, RoundTripper, Url, content_length};

pub use config::Config;
pub use errors::{
    NotModifiedError, PartialResponseError, RequestCanceledError, RequestError, RequestSchemeError,
    RequestTimeoutError, ResponseStatusError, TooManyRedirectsError, wrap_error,
};
pub use fetcher::{CookieJar, Fetcher};
pub use request::Request;

#[cfg(test)]
mod tests;
