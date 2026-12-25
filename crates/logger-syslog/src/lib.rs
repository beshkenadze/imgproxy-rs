//! Port of the Go `logger/syslog` package and of the part of Go `log/syslog`
//! that it uses.
//!
//! The logger owns the hook trait and depends on this crate, so the hook has a
//! [`Level`] of its own.

mod config;
mod writer;

use imgproxy_base::errctx::Result;

pub use config::{Config, Level};
use writer::{Severity, Writer};

/// Sends log lines to syslog.
pub struct Hook {
    writer: Writer,
    level: Level,
}

impl Hook {
    /// `None` if syslog is not enabled in the config.
    pub fn new(config: &Config) -> Result<Option<Self>> {
        config.validate()?;

        if !config.enabled {
            return Ok(None);
        }

        Ok(Some(Self {
            writer: Writer::dial(&config.network, &config.addr, &config.tag)?,
            level: config.level,
        }))
    }

    pub fn enabled(&self, level: Level) -> bool {
        level >= self.level
    }

    pub fn fire(&self, level: Level, message: &[u8]) -> Result<()> {
        let severity = match level {
            Level::Debug => Severity::Debug,
            Level::Info => Severity::Info,
            Level::Warn => Severity::Warning,
            Level::Error | Level::Critical => Severity::Error,
        };
        self.writer.write(severity, message)
    }
}
