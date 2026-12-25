use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};

use imgproxy_base::errctx::{Error, Result};

use crate::buffer::Buffer;
use crate::{Attr, Config, Level, Record, Value, formatter};

/// A log hook.
pub trait Hook: Send + Sync {
    /// Whether the hook wants the records of this level.
    fn enabled(&self, level: Level) -> bool;

    /// Gets every record that the hook is enabled for.
    ///
    /// `groups` are the attribute groups of the handler, use
    /// [`process_groups`] to walk them. `formatted` is the line as it goes to
    /// the output. The handler is locked during the call, so a hook must not
    /// log.
    fn fire(&self, record: &Record, groups: &[Attr], formatted: &[u8]) -> Result<()>;
}

/// Writes records to an output and passes them to hooks (Go `slog.Handler`).
pub struct Handler {
    /// Shared with the handlers derived from this one.
    out: Arc<Mutex<Box<dyn Write + Send>>>,
    config: Config,

    /// Attribute groups added with [`Handler::with_attrs`] and
    /// [`Handler::with_group`]. Every group is a child of the previous one; the
    /// attributes of an unnamed group belong to its parent.
    groups: Vec<Attr>,

    hooks: RwLock<Vec<Arc<dyn Hook>>>,
}

impl Handler {
    pub fn new(out: impl Write + Send + 'static, config: Config) -> Self {
        Self {
            out: Arc::new(Mutex::new(Box::new(out))),
            config,
            groups: Vec::new(),
            hooks: RwLock::default(),
        }
    }

    pub fn add_hook(&self, hook: Arc<dyn Hook>) {
        self.hooks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(hook);
    }

    /// The minimum level.
    pub fn level(&self) -> Level {
        self.config.level
    }

    /// Whether the output or a hook wants the records of this level.
    pub fn enabled(&self, level: Level) -> bool {
        level >= self.config.level || self.hooks().iter().any(|hook| hook.enabled(level))
    }

    /// A handler that adds `attrs` to every record.
    pub fn with_attrs(&self, attrs: Vec<Attr>) -> Self {
        self.derive((!attrs.is_empty()).then(|| Attr::new("", attrs)))
    }

    /// A handler that puts the attributes of every record in a group.
    pub fn with_group(&self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.derive((!name.is_empty()).then(|| Attr::new(name, Vec::new())))
    }

    fn derive(&self, group: Option<Attr>) -> Self {
        Self {
            out: Arc::clone(&self.out),
            config: self.config.clone(),
            groups: self.groups.iter().cloned().chain(group).collect(),
            hooks: RwLock::new(self.hooks().clone()),
        }
    }

    /// Go `slog.Logger.LogAttrs`: handles the record if its level is enabled.
    pub fn log(&self, level: Level, msg: impl Into<String>, attrs: Vec<Attr>) {
        if self.enabled(level) {
            // `handle` has already written the error to stderr.
            let _ = self.handle(&Record::new(level, msg, attrs));
        }
    }

    /// Writes the record and fires the hooks.
    pub fn handle(&self, record: &Record) -> Result<()> {
        let buf = self.format(record);
        let line = buf.as_str().as_bytes();

        let mut results = Vec::new();
        {
            let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);

            if record.level >= self.config.level {
                results.push(out.write_all(line).map_err(Error::from));
            }

            for hook in self.hooks().iter().filter(|h| h.enabled(record.level)) {
                results.push(hook.fire(record, &self.groups, line));
            }
        }

        imgproxy_env::join(results).inspect_err(|err| self.write_error(err))
    }

    fn hooks(&self) -> RwLockReadGuard<'_, Vec<Arc<dyn Hook>>> {
        self.hooks.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn format(&self, record: &Record) -> Buffer {
        let mut groups = &self.groups[..];

        // Without attributes in the record itself, the empty groups at the end
        // have nothing to show.
        if record.attrs.iter().all(|attr| attr.value.is_empty_group()) {
            while let [rest @ .., last] = groups
                && last.value.is_empty_group()
            {
                groups = rest;
            }
        }

        let mut buf = Buffer::new();
        formatter::format(self.config.format, record, groups, &mut buf);
        buf.push('\n');
        buf
    }

    /// Writes a logging error to stderr.
    fn write_error(&self, err: &Error) {
        let record = Record::new(
            Level::Error,
            "An error occurred during logging",
            vec![Attr::new("error", err)],
        );
        let _ = io::stderr().write_all(self.format(&record).as_str().as_bytes());
    }
}

/// One step of [`process_groups`]: open the group `name`, if there is one, then
/// add `attrs` to the group opened last.
pub struct GroupStep<'a> {
    pub name: Option<&'a str>,
    pub attrs: &'a [Attr],
}

/// Walks the groups passed to a hook or a formatter (Go `ProcessGroups`).
pub fn process_groups(groups: &[Attr]) -> impl Iterator<Item = GroupStep<'_>> {
    groups.iter().map(|group| GroupStep {
        name: (!group.key.is_empty()).then_some(&*group.key),
        attrs: match &group.value {
            Value::Group(attrs) => attrs,
            _ => &[],
        },
    })
}
