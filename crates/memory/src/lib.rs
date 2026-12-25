//! Port of the Go `memory` package.

use imgproxy_vips::stats;

/// Does nothing. Go returns the free memory of its heap to the OS here, which
/// Rust does not need, and calls `malloc_trim` on Linux with glibc, which
/// needs `unsafe` and so belongs to `imgproxy-vips`.
pub fn free() {}

/// Logs the memory use of libvips. The Go statistics have no counterpart.
pub fn log_stats() {
    const MB: i64 = 1024 * 1024;

    tracing::debug!(
        cur = stats::memory() as i64 / MB,
        max = stats::memory_highwater() as i64 / MB,
        allocs = stats::allocs() as i64,
        "VIPS MEMORY USAGE"
    );
}
