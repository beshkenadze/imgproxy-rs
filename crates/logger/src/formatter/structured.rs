use super::{Formatter, Specials, append_text_value, level_name};
use crate::buffer::Buffer;
use crate::text::format_date_time;
use crate::{Attr, Record, Value};

struct Structured<'a, 'b> {
    buf: &'b mut Buffer,
    specials: Specials<'a>,
    /// The names of the open groups, each with a dot after it.
    prefix: Buffer,
}

pub(super) fn format(record: &Record, groups: &[Attr], buf: &mut Buffer) {
    let mut f = Structured {
        buf,
        specials: Specials::default(),
        prefix: Buffer::default(),
    };

    f.append_key("time");
    f.buf
        .append_display(format_args!("\"{}\"", format_date_time(record.time)));

    f.append_key("level");
    f.buf.append_quoted(level_name(record.level));

    f.append_key("msg");
    f.buf.append_quoted(&record.message);

    f.append_all(groups, record);

    // Go does not close the groups of the handler first, so the special
    // attributes get their prefix.
    f.append_error_and_source();
    if let Some(stack) = f.specials.stack {
        f.append_pair(stack);
    }
}

impl<'a> Formatter<'a> for Structured<'a, '_> {
    fn specials(&mut self) -> &mut Specials<'a> {
        &mut self.specials
    }

    fn in_group(&self) -> bool {
        !self.prefix.is_empty()
    }

    fn open_group(&mut self, name: &str) {
        self.prefix.append_raw(name);
        self.prefix.push('.');
    }

    fn close_group(&mut self, name: &str) {
        self.prefix.remove(name.len() + 1);
    }

    fn append_key(&mut self, key: &str) {
        if !self.buf.is_empty() {
            self.buf.push(' ');
        }
        if self.prefix.is_empty() {
            self.buf.append_string(key);
        } else {
            self.buf
                .append_string(&format!("{}{key}", self.prefix.as_str()));
        }
        self.buf.push('=');
    }

    fn append_value(&mut self, value: &Value) {
        append_text_value(self.buf, value, true);
    }
}
