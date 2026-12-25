//! Port of the Go `fetcher/transport` package: dispatches requests to the
//! transport registered for the scheme of the source URL.
//! `fetcher/transport/generichttp` is the [`generichttp`] module.
//!
//! The storages of S3, GCS, Azure and Swift are not ported. To add one, load
//! its config in [`Config`] and register it in `Transport::new` like `fs`.

mod config;
mod error;
pub mod generichttp;
mod round_tripper;
mod schemes;
mod transport;
mod url;

pub use imgproxy_storage::{Body, Context, ContextError, content_length};

pub use config::Config;
pub use error::error_chain;
pub use round_tripper::{Request, RoundTripper, StorageRoundTripper};
pub use schemes::*;
pub use transport::Transport;
pub use url::{Url, UrlError, Userinfo, escape_url, get_bucket_and_key, source_path};
