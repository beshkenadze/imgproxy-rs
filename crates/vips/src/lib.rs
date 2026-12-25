//! Port of the Go `vips` package: a safe wrapper over libvips and the C shim
//! in `csrc/`.
//!
//! # Threads
//!
//! - Call [`init`] once, before anything else. Without it every load fails.
//! - Do all the work of one request on one OS thread, in one blocking closure,
//!   and keep a [`CleanupGuard`] there, created before the first [`Image`]:
//!   libvips keeps per-thread buffers that only [`cleanup`] releases.
//! - [`Image`] is `Send`, not `Sync`. A thread that an image was moved to needs
//!   its own [`cleanup`].
//! - libvips has one error buffer per process, not per thread, and [`cleanup`]
//!   clears it. As in Go, an operation that fails while another thread fails or
//!   cleans up can report the other thread's message, or an empty one.
//! - libvips calls the reader given to [`Image::load`] from its own worker
//!   threads, until the last image made from it is dropped.

mod config;
mod errors;
mod ffi;
mod glib_log;
mod image;
mod interpretation;
mod lifecycle;
mod save_buffer;
mod source;
pub mod stats;
mod support;
mod webp_preset;

pub use config::Config;
pub use errors::VipsError;
pub use image::Image;
pub use interpretation::Interpretation;
pub use lifecycle::{
    CleanupGuard, DeadlineExceeded, cleanup, gif_resolution_limit, health, init, shutdown,
};
pub use save_buffer::EncodedImage;
pub use support::{
    disable_load_support, disable_save_support, init_for_tests, reset_load_support,
    reset_save_support, supports_load, supports_save,
};
pub use webp_preset::{WEBP_PRESETS, WebpPreset};

fn gbool(b: bool) -> ffi::gboolean {
    b.into()
}
