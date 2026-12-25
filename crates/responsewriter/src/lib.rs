//! Port of the Go `server/responsewriter` package.
//!
//! [`Writer`] is the Go `Writer`: it prepares the headers of an image response.
//! It writes to an [`HttpResponseWriter`], the counterpart of the
//! `http.ResponseWriter` that Go's `net/http` gives to a handler.

mod config;
mod factory;
mod http_writer;
mod writer;

pub use config::Config;
pub use factory::Factory;
pub use http_writer::{
    Aborted, HttpResponseWriter, PendingResponse, ResponseBody, WriteDeadline, WriteError,
    new_response,
};
pub use writer::{CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY_MEDIA, Writer};
