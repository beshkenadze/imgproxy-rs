//! The reader behind `VipsImgproxySource`: `csrc/source.c` calls the
//! `extern "C"` functions below from libvips threads.

use std::ffi::{CStr, c_int, c_void};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::slice;
use std::sync::{Mutex, PoisonError};

use crate::errors::vips_error;
use crate::ffi;

trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// libvips serialises the reads of one source; the lock keeps the callbacks
/// sound without relying on that.
type Reader = Mutex<Box<dyn ReadSeek>>;

/// An owned reference to a `VipsImgproxySource`. Lazy images made from the
/// source hold their own references.
pub(crate) struct Source(NonNull<ffi::VipsImgproxySource>);

impl Source {
    /// libvips must be running.
    pub(crate) fn new(reader: impl Read + Seek + Send + 'static) -> Self {
        let reader: Box<Reader> = Box::new(Mutex::new(Box::new(reader)));
        let handle = Box::into_raw(reader).expose_provenance();

        // SAFETY: the source takes the handle over and passes it to
        // `closeImgproxyReader` when it is disposed.
        let source = unsafe { ffi::vips_new_imgproxy_source(handle) };
        Self(NonNull::new(source).expect("g_object_new aborts on failure"))
    }

    pub(crate) fn as_ptr(&self) -> *mut ffi::VipsImgproxySource {
        self.0.as_ptr()
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: this is the reference that `new` created.
        unsafe { ffi::unref_imgproxy_source(self.0.as_ptr()) }
    }
}

fn reader_ptr(handle: usize) -> *mut Reader {
    std::ptr::with_exposed_provenance_mut(handle)
}

/// Runs `f` on the reader; an error or a panic goes to the libvips error buffer
/// and becomes -1.
///
/// # Safety
///
/// `handle` must come from [`Source::new`] and not be closed yet.
unsafe fn with_reader(
    function: &CStr,
    handle: usize,
    f: impl FnOnce(&mut dyn ReadSeek) -> Result<i64, String>,
) -> i64 {
    // SAFETY: guaranteed by the caller.
    let reader = unsafe { &*reader_ptr(handle) };

    let result = catch_unwind(AssertUnwindSafe(|| {
        f(&mut **reader.lock().unwrap_or_else(PoisonError::into_inner))
    }));

    match result {
        Ok(Ok(n)) => n,
        Ok(Err(msg)) => {
            vips_error(function, &msg);
            -1
        }
        Err(_) => {
            vips_error(function, "the reader panicked");
            -1
        }
    }
}

/// # Safety
///
/// Called once per source, by its GObject dispose, after the last read or seek.
#[unsafe(no_mangle)]
unsafe extern "C" fn closeImgproxyReader(handle: usize) {
    // SAFETY: `Source::new` made the handle from a box.
    let reader = unsafe { Box::from_raw(reader_ptr(handle)) };

    if catch_unwind(AssertUnwindSafe(|| drop(reader))).is_err() {
        tracing::error!("the image source reader panicked on drop");
    }
}

/// # Safety
///
/// See [`with_reader`].
#[unsafe(no_mangle)]
unsafe extern "C" fn imgproxyReaderSeek(handle: usize, offset: i64, whence: c_int) -> i64 {
    // SAFETY: the source is alive during its own callback.
    unsafe {
        with_reader(c"imgproxyReaderSeek", handle, |reader| {
            let pos = match whence {
                0 => SeekFrom::Start(
                    u64::try_from(offset).map_err(|_| "failed to seek: negative position")?,
                ),
                1 => SeekFrom::Current(offset),
                2 => SeekFrom::End(offset),
                _ => return Err("failed to seek: invalid whence".into()),
            };

            reader
                .seek(pos)
                .map(|pos| pos as i64)
                .map_err(|err| format!("failed to seek: {err}"))
        })
    }
}

/// # Safety
///
/// See [`with_reader`]. `pointer` must be valid for writes of `size` bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn imgproxyReaderRead(handle: usize, pointer: *mut c_void, size: i64) -> i64 {
    if size <= 0 {
        return 0;
    }
    let size = size as usize;

    // SAFETY: libvips passes a buffer of `size` bytes. It can be uninitialised,
    // and a `Read` implementation may look at it, so it is zeroed first.
    let buf = unsafe {
        pointer.cast::<u8>().write_bytes(0, size);
        slice::from_raw_parts_mut(pointer.cast::<u8>(), size)
    };

    // SAFETY: the source is alive during its own callback.
    unsafe {
        with_reader(c"imgproxyReaderRead", handle, |reader| {
            loop {
                match reader.read(buf) {
                    // libvips would read past the buffer.
                    Ok(n) if n > size => return Err("the reader returned a bad length".into()),
                    Ok(n) => return Ok(n as i64),
                    Err(err) if err.kind() == ErrorKind::Interrupted => {}
                    Err(err) => {
                        return Err(format!("error reading from imgproxy source: {err}"));
                    }
                }
            }
        })
    }
}
