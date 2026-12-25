use imgproxy_base::errctx::Result;
use imgproxy_logger_syslog as syslog;

use crate::{Attr, Hook, Level, Record};

struct SyslogHook(syslog::Hook);

/// `None` if syslog is not enabled in the config.
pub(crate) fn new_hook(config: &syslog::Config) -> Result<Option<impl Hook + use<>>> {
    let hook = syslog::Hook::new(config)
        .map_err(|err| err.with_prefix("unable to connect to syslog daemon"))?;
    Ok(hook.map(SyslogHook))
}

impl Hook for SyslogHook {
    fn enabled(&self, level: Level) -> bool {
        self.0.enabled(syslog_level(level))
    }

    fn fire(&self, record: &Record, _groups: &[Attr], formatted: &[u8]) -> Result<()> {
        self.0.fire(syslog_level(record.level), formatted)
    }
}

pub(crate) fn syslog_level(level: Level) -> syslog::Level {
    match level {
        Level::Debug => syslog::Level::Debug,
        Level::Info => syslog::Level::Info,
        Level::Warn => syslog::Level::Warn,
        Level::Error => syslog::Level::Error,
        Level::Critical => syslog::Level::Critical,
    }
}
