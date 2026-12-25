//! Port of the Go `asyncbuffer` package: a buffer that reads its source in the
//! background, while any number of readers read and seek over the data that has
//! arrived and block for the rest.
//!
//! A source error is stored. A [`Reader`] returns it only when it reaches the
//! point where the error occurred; [`AsyncBuffer::error`] returns it at once.
//!
//! The filling side is a tokio task. The waiting methods come in two forms:
//! the plain one blocks the OS thread and needs no runtime (do not call it on
//! a runtime worker), the `_async` one is for async code.

mod buffer;
mod cond;
mod error;
mod latch;
mod reader;
#[cfg(test)]
mod tests;

pub use buffer::{AsyncBuffer, CHUNK_SIZE, FinishFn, PAUSE_THRESHOLD};
pub use error::Error;
pub use reader::Reader;
