use std::fmt;
use std::mem;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_imagetype::Type;

use crate::provider::{Chunks, Provider, Reader};

pub type CancelFn = Box<dyn FnOnce() + Send>;

/// The data of an image and its format.
///
/// A clone is cheap and refers to the same data. When the last clone is
/// dropped, the data is closed: a download that still runs stops, its
/// [`Reader`]s and [`Chunks`] fail from then on, and the functions from
/// [`ImageData::add_cancel`] run. Keep a clone for as long as something reads.
#[derive(Clone)]
pub struct ImageData(Arc<Inner>);

pub(crate) struct Inner {
    pub(crate) provider: Provider,
    pub(crate) format: Type,
    cancel: Mutex<Vec<CancelFn>>,
}

impl Inner {
    pub(crate) fn new(provider: Provider, format: Type) -> Self {
        Self {
            provider,
            format,
            cancel: Mutex::default(),
        }
    }
}

impl From<Inner> for ImageData {
    fn from(inner: Inner) -> Self {
        Self(Arc::new(inner))
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.provider.close();

        let cancels = self
            .cancel
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        for cancel in mem::take(cancels) {
            cancel();
        }
    }
}

impl ImageData {
    pub fn from_bytes_with_format(format: Type, data: impl Into<Bytes>) -> Self {
        Inner::new(Provider::Bytes(data.into()), format).into()
    }

    /// Uses the memory of `owner` without a copy. `owner` is dropped together
    /// with the last user of the data, which can be a [`Reader`] or a piece
    /// from [`Chunks`] that outlives the image data.
    pub fn from_owner_with_format<T>(format: Type, owner: T) -> Self
    where
        T: AsRef<[u8]> + Send + 'static,
    {
        Self::from_bytes_with_format(format, Bytes::from_owner(owner))
    }

    pub fn format(&self) -> Type {
        self.0.format
    }

    /// Returns a new blocking reader at the beginning of the data.
    pub fn reader(&self) -> Reader {
        self.0.provider.reader()
    }

    /// Returns the data from the beginning for async code.
    pub fn chunks(&self) -> Chunks {
        self.0.provider.chunks()
    }

    /// Returns the size of the data in bytes. Blocks the thread until the data
    /// is downloaded; fails if the download does.
    pub fn size(&self) -> Result<i64> {
        self.0.provider.size()
    }

    /// The async form of [`size`](Self::size).
    pub async fn size_async(&self) -> Result<i64> {
        self.0.provider.size_async().await
    }

    /// The error that occurred while the data was read from the source, even
    /// if no reader has reached it yet. Does not wait for the download.
    pub fn error(&self) -> Option<Error> {
        self.0.provider.error()
    }

    /// Adds a function that runs once, when the last clone is dropped. It must
    /// not hold a clone of the image data: such a clone is never dropped.
    pub fn add_cancel(&self, cancel: impl FnOnce() + Send + 'static) {
        self.0
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(cancel));
    }
}

impl fmt::Debug for ImageData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("format", &self.0.format)
            .finish_non_exhaustive()
    }
}
