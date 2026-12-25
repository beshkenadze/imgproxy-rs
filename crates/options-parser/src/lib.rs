//! Port of the Go `options/parser` package: parses the request path into the
//! processing options and the source image URL.
//!
//! Go passes a `context.Context` around for the base of the documentation URL
//! only, and nothing sets it, so there is no such parameter here.

mod apply;
mod config;
mod errors;
mod parse;
mod parser;
mod presets;
mod processing_options;
mod strconv;
mod url;
mod url_options;

#[cfg(test)]
mod tests;

pub use config::*;
pub use errors::{
    ForbiddenOptionError, InvalidUrlError, OptionArgumentError, SecurityOptionsError,
    UnknownOptionError,
};
pub use parser::Parser;
