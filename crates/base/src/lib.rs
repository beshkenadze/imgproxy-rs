//! Leaf packages of imgproxy that everything else builds on.

pub mod context;
pub mod errctx;
pub mod imath;
pub mod oserr;

/// The upstream imgproxy version this port follows (Go `version.Version`).
pub const VERSION: &str = "4.0.28";
