use super::{Formatter, Specials, append_text_value};
use crate::buffer::Buffer;
use crate::text::format_date_time;
use crate::{Attr, Level, Record, Value};

const COLOR_STACK: &str = "\x1b[2m"; // Dimmed default
const COLOR_RESET: &str = "\x1b[0m";

struct Pretty<'a, 'b> {
    buf: &'b mut Buffer,
    specials: Specials<'a>,
    color: &'static str,
    groups_opened: usize,
}

pub(super) fn format(record: &Record, groups: &[Attr], buf: &mut Buffer) {
    let (color, color_bold) = colors(record.level);
    let mut f = Pretty {
        buf,
        specials: Specials::default(),
        color,
        groups_opened: 0,
    };

    f.buf.append_display(format_args!(
        "{} {color_bold}{}{COLOR_RESET} {}",
        format_date_time(record.time),
        level_mark(record.level),
        record.message,
    ));

    f.append_all(groups, record);
    while f.groups_opened > 0 {
        f.close_group("");
    }

    f.append_error_and_source();
    if let Some(stack) = f.specials.stack {
        f.buf
            .append_display(format_args!("\n{COLOR_STACK}{}{COLOR_RESET}", stack.value));
    }
}

/// The thin and the bold color of a level.
fn colors(level: Level) -> (&'static str, &'static str) {
    match level {
        Level::Debug => ("\x1b[34m", "\x1b[1;34m"), // Blue
        Level::Info => ("\x1b[32m", "\x1b[1;32m"),  // Green
        Level::Warn => ("\x1b[33m", "\x1b[1;33m"),  // Yellow
        Level::Error | Level::Critical => ("\x1b[31m", "\x1b[1;31m"), // Red
    }
}

fn level_mark(level: Level) -> &'static str {
    match level {
        Level::Debug => "[DBG]",
        Level::Info => "[INF]",
        Level::Warn => "[WRN]",
        Level::Error => "[ERR]",
        Level::Critical => "[CRT]",
    }
}

impl<'a> Formatter<'a> for Pretty<'a, '_> {
    fn specials(&mut self) -> &mut Specials<'a> {
        &mut self.specials
    }

    fn in_group(&self) -> bool {
        self.groups_opened > 0
    }

    fn open_group(&mut self, name: &str) {
        self.groups_opened += 1;
        self.append_key(name);
        self.buf.push('{');
    }

    fn close_group(&mut self, _name: &str) {
        self.groups_opened -= 1;
        self.buf.append_raw(" }");
    }

    fn append_key(&mut self, key: &str) {
        self.buf.push(' ');
        self.buf.append_raw(self.color);
        self.buf.append_string(key);
        self.buf.append_raw(COLOR_RESET);
        self.buf.push('=');
    }

    fn append_value(&mut self, value: &Value) {
        append_text_value(self.buf, value, false);
    }
}
