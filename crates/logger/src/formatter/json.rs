use super::{Formatter, Specials, level_name};
use crate::buffer::Buffer;
use crate::text::format_rfc3339;
use crate::{Attr, Record, Value};

struct Json<'a, 'b> {
    buf: &'b mut Buffer,
    specials: Specials<'a>,
    needs_separator: bool,
    groups_opened: usize,
}

pub(super) fn format(record: &Record, groups: &[Attr], buf: &mut Buffer, gcp_style: bool) {
    let (level_key, message_key) = if gcp_style {
        ("severity", "message")
    } else {
        ("level", "msg")
    };

    let mut f = Json {
        buf,
        specials: Specials::default(),
        needs_separator: false,
        groups_opened: 0,
    };

    f.buf.push('{');

    f.append_key("time");
    f.append_value(&Value::Time(record.time));

    f.append_key(level_key);
    append_json_string(f.buf, level_name(record.level));

    f.append_key(message_key);
    append_json_string(f.buf, &record.message);

    f.append_all(groups, record);
    while f.groups_opened > 0 {
        f.close_group("");
    }

    f.append_error_and_source();
    if let Some(stack) = f.specials.stack {
        f.append_pair(stack);
    }

    f.buf.push('}');
}

impl<'a> Formatter<'a> for Json<'a, '_> {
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
        self.needs_separator = false;
    }

    fn close_group(&mut self, _name: &str) {
        self.groups_opened -= 1;
        self.buf.push('}');
        self.needs_separator = true;
    }

    fn append_key(&mut self, key: &str) {
        if self.needs_separator {
            self.buf.push(',');
        }
        self.needs_separator = true;

        append_json_string(self.buf, key);
        self.buf.push(':');
    }

    fn append_value(&mut self, value: &Value) {
        match value {
            Value::String(v) | Value::Error(v) => append_json_string(self.buf, v),
            Value::ErrorWithDocs { message, .. } => append_json_string(self.buf, message),
            Value::Any { json, .. } => self.buf.append_raw(json),
            Value::Int(v) => self.buf.append_display(v),
            Value::Uint(v) => self.buf.append_display(v),
            Value::Float(v) => append_json_float(self.buf, *v),
            Value::Bool(v) => self.buf.append_display(v),
            Value::Duration(v) => self.buf.append_display(v.as_nanos()),
            Value::Time(v) => self
                .buf
                .append_display(format_args!("\"{}\"", format_rfc3339(*v))),
            // Only a special attribute gets here with a group. Go marshals the
            // `[]slog.Attr`, and `slog.Value` has no exported fields.
            Value::Group(attrs) => {
                self.buf.push('[');
                for (i, attr) in attrs.iter().enumerate() {
                    if i > 0 {
                        self.buf.push(',');
                    }
                    self.buf.append_raw("{\"Key\":");
                    append_json_string(self.buf, &attr.key);
                    self.buf.append_raw(",\"Value\":{}}");
                }
                self.buf.push(']');
            }
        }
    }
}

/// Go `encoding/json` without the HTML escaping.
fn append_json_string(buf: &mut Buffer, s: &str) {
    buf.push('"');
    for c in s.chars() {
        match c {
            '"' => buf.append_raw("\\\""),
            '\\' => buf.append_raw("\\\\"),
            '\x08' => buf.append_raw("\\b"),
            '\x0c' => buf.append_raw("\\f"),
            '\n' => buf.append_raw("\\n"),
            '\r' => buf.append_raw("\\r"),
            '\t' => buf.append_raw("\\t"),
            '\0'..='\x1f' | '\u{2028}' | '\u{2029}' => {
                buf.append_display(format_args!("\\u{:04x}", u32::from(c)));
            }
            _ => buf.push(c),
        }
    }
    buf.push('"');
}

fn append_json_float(buf: &mut Buffer, v: f64) {
    if !v.is_finite() {
        buf.append_raw("\"<json marshal error>\"");
    } else if v == 0.0 || (1e-6..1e21).contains(&v.abs()) {
        buf.append_display(v);
    } else {
        let s = format!("{v:e}");
        if v.abs() < 1.0 {
            buf.append_raw(&s);
        } else {
            buf.append_raw(&s.replace('e', "e+"));
        }
    }
}
