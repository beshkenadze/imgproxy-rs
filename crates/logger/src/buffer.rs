use std::fmt::{Display, Write};

/// A string with some additional convenience methods. Go also pools these
/// buffers; here each record allocates its own.
#[derive(Default)]
pub(crate) struct Buffer(String);

impl Buffer {
    pub fn new() -> Self {
        // Reserve some capacity to not re-allocate on short logs.
        Self(String::with_capacity(1024))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(&mut self, c: char) {
        self.0.push(c);
    }

    pub fn append_raw(&mut self, s: &str) {
        self.0.push_str(s);
    }

    pub fn append_display(&mut self, v: impl Display) {
        let _ = write!(self.0, "{v}");
    }

    /// Appends the string as it is if it needs no escaping, else quotes it.
    pub fn append_string(&mut self, s: &str) {
        if s.bytes().all(is_quote_safe) {
            self.append_raw(s);
        } else {
            self.append_quoted(s);
        }
    }

    /// Go `strconv.AppendQuote`.
    pub fn append_quoted(&mut self, s: &str) {
        self.push('"');
        for c in s.chars() {
            match c {
                '"' => self.append_raw("\\\""),
                '\\' => self.append_raw("\\\\"),
                '\x07' => self.append_raw("\\a"),
                '\x08' => self.append_raw("\\b"),
                '\x0c' => self.append_raw("\\f"),
                '\n' => self.append_raw("\\n"),
                '\r' => self.append_raw("\\r"),
                '\t' => self.append_raw("\\t"),
                '\x0b' => self.append_raw("\\v"),
                ' '..='~' => self.push(c),
                _ if c.is_ascii() => self.append_display(format_args!("\\x{:02x}", u32::from(c))),
                _ if is_print(c) => self.push(c),
                _ if u32::from(c) < 0x10000 => {
                    self.append_display(format_args!("\\u{:04x}", u32::from(c)));
                }
                _ => self.append_display(format_args!("\\U{:08x}", u32::from(c))),
            }
        }
        self.push('"');
    }

    /// Removes the last `n` bytes.
    pub fn remove(&mut self, n: usize) {
        self.0.truncate(self.0.len().saturating_sub(n));
    }
}

fn is_quote_safe(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b':' | b'=' | b'\\' | b'`' | b'{' | b'}')
}

/// Go `strconv.IsPrint` for a non-ASCII character.
///
/// `escape_debug` uses the same definition, but it also escapes a combining
/// mark at the start of a string, so `c` goes after a letter.
fn is_print(c: char) -> bool {
    let mut buf = [b'a'; 5];
    let len = 1 + c.encode_utf8(&mut buf[1..]).len();
    std::str::from_utf8(&buf[..len]).is_ok_and(|s| s.escape_debug().count() == 2)
}
