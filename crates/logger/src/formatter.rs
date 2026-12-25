//! What the formatters have in common.

mod json;
mod pretty;
mod structured;

use crate::buffer::Buffer;
use crate::config::Format;
use crate::handler::process_groups;
use crate::text::{format_date_time, format_duration, format_float};
use crate::{Attr, Level, Record, Value};

/// Formats a record, with the groups of its handler, without a line break.
pub(crate) fn format(format: Format, record: &Record, groups: &[Attr], buf: &mut Buffer) {
    match format {
        Format::Structured => structured::format(record, groups, buf),
        Format::Pretty => pretty::format(record, groups, buf),
        Format::Json => json::format(record, groups, buf, false),
        Format::Gcp => json::format(record, groups, buf, true),
    }
}

/// Attributes that go to the end of the line, if they are not in a group.
#[derive(Default)]
struct Specials<'a> {
    error: Option<&'a Attr>,
    source: Option<&'a Attr>,
    stack: Option<&'a Attr>,
}

impl<'a> Specials<'a> {
    /// Returns false if the attribute is not a special one.
    fn save(&mut self, attr: &'a Attr) -> bool {
        let slot = match &*attr.key {
            "error" => &mut self.error,
            "source" => &mut self.source,
            "stack" => &mut self.stack,
            _ => return false,
        };
        *slot = Some(attr);
        true
    }
}

trait Formatter<'a> {
    fn specials(&mut self) -> &mut Specials<'a>;
    fn in_group(&self) -> bool;
    fn open_group(&mut self, name: &str);
    fn close_group(&mut self, name: &str);
    fn append_key(&mut self, key: &str);
    fn append_value(&mut self, value: &Value);

    fn append_all(&mut self, groups: &'a [Attr], record: &'a Record) {
        for group in process_groups(groups) {
            if let Some(name) = group.name {
                self.open_group(name);
            }
            self.append_attributes(group.attrs);
        }
        self.append_attributes(&record.attrs);
    }

    fn append_attributes(&mut self, attrs: &'a [Attr]) {
        for attr in attrs {
            self.append_attribute(attr);
        }
    }

    fn append_attribute(&mut self, attr: &'a Attr) {
        if attr.value.is_empty_group() {
            return;
        }

        if !self.in_group() && self.specials().save(attr) {
            return;
        }

        let Value::Group(attrs) = &attr.value else {
            self.append_pair(attr);
            return;
        };

        // Unnamed groups are sets of regular attributes.
        let named = !attr.key.is_empty();
        if named {
            self.open_group(&attr.key);
        }
        self.append_attributes(attrs);
        if named {
            self.close_group(&attr.key);
        }
    }

    fn append_pair(&mut self, attr: &Attr) {
        self.append_key(&attr.key);
        self.append_value(&attr.value);
    }

    fn append_error_and_source(&mut self) {
        if let Some(error) = self.specials().error {
            self.append_pair(error);

            if let Value::ErrorWithDocs { docs_url, .. } = &error.value
                && !docs_url.is_empty()
            {
                self.append_key("error_docs_url");
                self.append_value(&Value::String(docs_url.clone()));
            }
        }
        if let Some(source) = self.specials().source {
            self.append_pair(source);
        }
    }
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Debug => "DEBUG",
        Level::Info => "INFO",
        Level::Warn => "WARNING",
        Level::Error => "ERROR",
        Level::Critical => "CRITICAL",
    }
}

/// Appends a value for the text formats.
fn append_text_value(buf: &mut Buffer, value: &Value, force_quote: bool) {
    let mut append_string = |s: &str| {
        if force_quote {
            buf.append_quoted(s);
        } else {
            buf.append_string(s);
        }
    };

    match value {
        Value::String(v) | Value::Error(v) => append_string(v),
        Value::ErrorWithDocs { message, .. } => append_string(message),
        Value::Any { text, .. } => append_string(text),
        Value::Duration(v) => append_string(&format_duration(*v)),
        Value::Group(_) => append_string(&value.to_string()),
        Value::Int(v) => buf.append_display(v),
        Value::Uint(v) => buf.append_display(v),
        Value::Float(v) => buf.append_raw(&format_float(*v)),
        Value::Bool(v) => buf.append_display(v),
        Value::Time(v) => buf.append_display(format_args!("\"{}\"", format_date_time(*v))),
    }
}
