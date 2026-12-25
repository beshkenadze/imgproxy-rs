//! Port of the Go `clientfeatures` package: detects from the request headers
//! which image formats and client hints the client supports.

mod config;
mod detector;
mod features;

pub use config::*;
pub use detector::Detector;
pub use features::Features;
