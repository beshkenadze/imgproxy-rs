use std::fmt::{self, Write as _};

use imgproxy_base::errctx;

/// The input is not well-formed XML. Decoder errors of any other type come
/// from the reader or from an unsupported encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError(String);

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SyntaxError {}

pub(crate) fn syntax_error(msg: &str, line: i64) -> errctx::Error {
    errctx::Error::new(SyntaxError(format!("{msg} (line {line})")))
        .with_public_message("SVG syntax error")
        .with_status_code(422)
}

/// Go's `%q` for a byte: a rune literal.
pub(crate) fn quote_byte(byte: u8) -> String {
    let mut out = String::from("'");
    escape(&mut out, char::from(byte), '\'');
    out.push('\'');
    out
}

/// Go's `%q` for a string.
pub(crate) fn quote_bytes(data: &[u8]) -> String {
    let mut out = String::from("\"");
    for chunk in data.utf8_chunks() {
        for c in chunk.valid().chars() {
            escape(&mut out, c, '"');
        }
        for byte in chunk.invalid() {
            let _ = write!(out, "\\x{byte:02x}");
        }
    }
    out.push('"');
    out
}

fn escape(out: &mut String, c: char, quote: char) {
    let short = match c {
        '\x07' => "\\a",
        '\x08' => "\\b",
        '\x0C' => "\\f",
        '\n' => "\\n",
        '\r' => "\\r",
        '\t' => "\\t",
        '\x0B' => "\\v",
        '\\' => "\\\\",
        _ => "",
    };
    let code = u32::from(c);

    // Writing to a String does not fail.
    let _ = if !short.is_empty() {
        out.write_str(short)
    } else if c == quote {
        write!(out, "\\{c}")
    } else if is_print(c) {
        out.write_char(c)
    } else if code < 0x20 || code == 0x7F {
        write!(out, "\\x{code:02x}")
    } else if code < 0x10000 {
        write!(out, "\\u{code:04x}")
    } else {
        write!(out, "\\U{code:08x}")
    };
}

/// Go's `strconv.IsPrint`, exact up to U+00FF. Above that, combining marks
/// count as not printable here.
fn is_print(c: char) -> bool {
    match c {
        ' '..='~' => true,
        '\u{7F}'..='\u{FF}' => c > '\u{A0}' && c != '\u{AD}',
        _ => !c.is_control() && !matches!(c.escape_debug().next(), Some('\\')),
    }
}
