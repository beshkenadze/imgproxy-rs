//! Port of the Go `security` package: URL signatures, allowed sources and
//! image limits.

mod checker;
mod config;
mod errors;
mod signature;
mod source;

pub use checker::{Checker, MAX_SRC_BANDS};
pub use config::*;
pub use errors::{ImageResolutionError, SignatureError, SourceUrlError};
