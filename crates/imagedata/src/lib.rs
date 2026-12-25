//! Port of the Go `imagedata` package: the data of an image, in memory or
//! still on its way from the source, and the ways to get it.
//!
//! Go's `Ref` and `Close` are the clone and the drop of [`ImageData`].

mod base64;
mod errors;
mod factory;
mod image_data;
mod new_from_reader;
mod provider;
mod response_limit;

pub use errors::FileSizeError;
pub use factory::{DownloadOptions, Factory};
pub use image_data::{CancelFn, ImageData};
pub use provider::{Chunks, Reader};
