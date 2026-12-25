//! Port of the Go `httpheaders/conditionalheaders` package: passes the
//! conditional headers between the user, imgproxy and the image source, and
//! applies the ETag and Last-Modified busters.

mod config;
mod factory;
mod request;

pub use config::*;
pub use factory::Factory;
pub use request::Request;
