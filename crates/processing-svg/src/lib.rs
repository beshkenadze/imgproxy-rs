//! Port of the Go `processing/svg` package: removes scripts and other active
//! content from SVG images.

mod config;
mod entities;
mod errors;
mod href;
mod html;
mod svg;

pub use config::Config;
pub use errors::SanitizeError;
pub use svg::Processor;
