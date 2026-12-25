//! Port of the root Go package `imgproxy` (`imgproxy.go`, `config.go`,
//! `init.go`): assembles the server from its parts.

mod config;
mod imgproxy;
mod init;

pub use config::{Config, HandlerConfigs};
pub use imgproxy::Imgproxy;
pub use init::{init, load_env, shutdown};
