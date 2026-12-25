//! Port of the Go `handlers/processing` package: checks an image request,
//! downloads the source image, processes it and responds with the result.

mod config;
mod handler;
mod request;

pub use config::Config;
pub use handler::{Handler, HandlerContext};
