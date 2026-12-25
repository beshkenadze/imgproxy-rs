//! What the error reporters of the port share. Not a Go package: each Go
//! reporter gets these parts from its SDK.

mod delivery;
mod report;
mod request;
mod stack;
mod system;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use delivery::{Capacity, Delivery, QueueFull};
pub use report::{Cause, Report, error_chain};
pub use request::{
    RemoteAddr, canonical_header_name, decoded_path, encode_query, escape_path, headers, host,
    parse_query, remote_addr,
};
pub use stack::{Frame, frames, own_frames};
pub use system::{GOARCH, GOOS, hostname};
