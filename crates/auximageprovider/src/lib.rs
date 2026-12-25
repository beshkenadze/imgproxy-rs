//! Port of the Go `auximageprovider` package: the source of the auxiliary
//! images, the watermark and the fallback image. The default implementation
//! keeps an image in memory.

mod static_config;
mod static_provider;

use http::HeaderMap;
use imgproxy_base::errctx::Result;
use imgproxy_imagedata::ImageData;
use imgproxy_options::Options;

pub use static_config::StaticConfig;
pub use static_provider::{StaticProvider, new_static_provider};

/// Gives an image and its headers for the options of a request.
///
/// Go's `Close` is the drop of the provider.
pub trait Provider: Send + Sync {
    /// Both the blocking image pipeline and async handlers call this, so it
    /// must not block. Go also passes the context, which nothing uses.
    fn get(&self, opts: &Options) -> Result<(ImageData, HeaderMap)>;
}
