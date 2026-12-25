//! Port of the Go `vips/stats` package.

use crate::ffi;

pub fn memory() -> f64 {
    // SAFETY: reads a counter under a statically initialised libvips mutex.
    unsafe { ffi::vips_tracked_get_mem() as f64 }
}

pub fn memory_highwater() -> f64 {
    // SAFETY: see `memory`.
    unsafe { ffi::vips_tracked_get_mem_highwater() as f64 }
}

pub fn allocs() -> f64 {
    // SAFETY: see `memory`.
    unsafe { ffi::vips_tracked_get_allocs().into() }
}
