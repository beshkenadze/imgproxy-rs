use std::ops::Deref;
use std::ptr::NonNull;
use std::{fmt, slice};

use crate::ffi;
use crate::lifecycle::Token;

/// An encoded image in memory that libvips allocated; freed on drop.
pub struct EncodedImage {
    target: NonNull<ffi::VipsTarget>,
    data: *const u8,
    len: usize,
    _token: Token,
}

// SAFETY: the target is complete, nobody else refers to it and its bytes never
// change; GObject reference counts are atomic.
unsafe impl Send for EncodedImage {}
// SAFETY: see above; `&EncodedImage` only reads the bytes.
unsafe impl Sync for EncodedImage {}

impl EncodedImage {
    /// # Safety
    ///
    /// `target` must be a memory target that a saver has completed. The caller
    /// gives up its reference.
    pub(crate) unsafe fn from_target(target: NonNull<ffi::VipsTarget>, token: Token) -> Self {
        let mut len = 0;
        // SAFETY: the caller guarantees a valid target. Its blob lives as long
        // as the target.
        let data = unsafe {
            let blob = (*target.as_ptr()).blob;
            if blob.is_null() {
                std::ptr::null()
            } else {
                ffi::vips_blob_get(blob, &mut len)
            }
        };

        Self {
            target,
            data: data.cast(),
            len: if data.is_null() { 0 } else { len },
            _token: token,
        }
    }
}

impl Deref for EncodedImage {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: `data` points to `len` bytes owned by `target`.
        unsafe { slice::from_raw_parts(self.data, self.len) }
    }
}

impl AsRef<[u8]> for EncodedImage {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl fmt::Debug for EncodedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedImage")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl Drop for EncodedImage {
    fn drop(&mut self) {
        // SAFETY: this is the reference that `from_target` took.
        unsafe { ffi::vips_unref_target(self.target.as_ptr()) }
    }
}
