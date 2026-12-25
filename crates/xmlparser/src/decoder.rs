use std::io::{self, Read, Write};

use imgproxy_base::errctx::{Error, Result};
use memchr::memmem;

use crate::charset::Charset;
use crate::errors::{quote_byte, quote_bytes, syntax_error};
use crate::reader::{ReadError, Reader};
use crate::tokens::{Comment, Directive, EndElement, ProcInst, StartElement, Text, Token};
use crate::{Attribute, Attributes, Name};

const END_TAG_START: &[u8] = b"</";
const PROC_INST_START: &[u8] = b"<?";
const PROC_INST_END: &[u8] = b"?>";
pub(crate) const COMMENT_START: &[u8] = b"<!--";
const COMMENT_END: &[u8] = b"-->";
const CDATA_START: &[u8] = b"<![CDATA[";
const CDATA_END: &[u8] = b"]]>";
const DOCTYPE_START: &[u8] = b"<!DOCTYPE";

const TARGET_XML: &[u8] = b"xml";

/// What stopped the decoder (Go `Decoder.err`).
enum Fault {
    Eof,
    Failed(Error),
}

impl From<ReadError> for Fault {
    fn from(err: ReadError) -> Self {
        match err {
            ReadError::Eof => Fault::Eof,
            ReadError::Io(err) => Fault::Failed(err.into()),
        }
    }
}

type Step<T> = std::result::Result<T, Fault>;

/// A streaming XML tokenizer.
pub struct Decoder<'a> {
    r: Reader<'a>,
    buf: Vec<u8>,
    fault: Option<Fault>,
    line: i64,
}

impl<'a> Decoder<'a> {
    pub fn new(r: impl Read + 'a) -> Self {
        let mut dec = Self {
            r: Reader::new(r),
            buf: Vec::new(),
            fault: None,
            line: 1,
        };
        dec.check_bom();
        dec
    }

    /// Returns the next token, or `None` at the end of the input (Go
    /// `io.EOF`).
    ///
    /// After an error or the end of the input every call returns the same
    /// result. Malformed input gives a [`SyntaxError`](crate::SyntaxError), a failure of the
    /// reader gives its [`io::Error`], or the [`Error`] that it carries.
    pub fn token(&mut self) -> Result<Option<Token>> {
        if self.fault.is_none() {
            match self.read_token() {
                Ok(token) => return Ok(Some(token)),
                Err(fault) => self.fault = Some(fault),
            }
        }

        match &self.fault {
            None | Some(Fault::Eof) => Ok(None),
            Some(Fault::Failed(err)) => Err(err.clone()),
        }
    }

    /// Writes the rest of the input to `w`.
    pub fn flush_to(&mut self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        self.r.write_to(w)
    }

    fn read_token(&mut self) -> Step<Token> {
        // If the next byte is not '<', this is plain text.
        if self.r.peek(1)?[0] != b'<' {
            return Ok(Token::Text(Text {
                data: self.read_text()?,
                cdata: false,
            }));
        }

        // Any possible valid tag has at least 2 bytes after '<'.
        let b = self.must_peek(3)?;

        if b.starts_with(END_TAG_START) {
            return Ok(Token::EndElement(self.read_end_tag()?));
        }
        if b.starts_with(PROC_INST_START) {
            return Ok(Token::ProcInst(self.read_proc_inst()?));
        }
        // These check only the start of the prefix, the readers check the
        // rest. Doctype goes last, because the others start with `<!` too.
        if b.starts_with(&COMMENT_START[..3]) {
            return Ok(Token::Comment(self.read_comment()?));
        }
        if b.starts_with(&CDATA_START[..3]) {
            return Ok(Token::Text(self.read_cdata()?));
        }
        if b.starts_with(&DOCTYPE_START[..2]) {
            return Ok(Token::Directive(self.read_doctype()?));
        }

        Ok(Token::StartElement(self.read_start_tag()?))
    }

    fn set_encoding(&mut self, encoding: &[u8]) -> bool {
        let Some(charset) = Charset::for_label(encoding) else {
            let label = quote_bytes(encoding);
            self.fault = Some(Fault::Failed(Error::text(format!(
                "can't create reader for encoding {label}: unsupported charset: {label}"
            ))));
            return false;
        };

        self.r.transcode_from(charset);
        true
    }

    fn check_bom(&mut self) {
        // Go ignores the error here, the first read will meet it again. It
        // also means that a BOM is not detected in inputs under 4 bytes.
        let Ok(b) = self.r.peek(4) else {
            return;
        };

        // UTF-32 is not a supported charset, so its BOMs always end up as an
        // error of the first `token` call.
        let (len, encoding): (usize, &[u8]) = match b {
            [0xEF, 0xBB, 0xBF, _] => (3, b""),
            [0x00, 0x00, 0xFE, 0xFF] => (4, b"utf-32be"),
            [0xFF, 0xFE, 0x00, 0x00] => (4, b"utf-32le"),
            [0xFE, 0xFF, ..] => (2, b"utf-16be"),
            [0xFF, 0xFE, ..] => (2, b"utf-16le"),
            _ => return,
        };

        self.r.consume(len);
        if !encoding.is_empty() {
            self.set_encoding(encoding);
        }
    }

    /// Reads text until `<` or the end of the input.
    fn read_text(&mut self) -> Step<Vec<u8>> {
        self.buf.clear();

        loop {
            let b = match self.r.fill_buf() {
                Ok(b) => b,
                Err(ReadError::Eof) => {
                    self.fault = Some(Fault::Eof);
                    break;
                }
                Err(err) => return Err(err.into()),
            };

            let end = memchr::memchr(b'<', b);
            let len = end.unwrap_or(b.len());
            self.buf.extend_from_slice(&b[..len]);
            self.discard(len);

            if end.is_some() {
                break;
            }
        }

        Ok(self.buf.clone())
    }

    fn read_start_tag(&mut self) -> Step<StartElement> {
        self.discard(1);

        let name = self.read_name("expected name after <")?;
        let mut attrs = Vec::new();
        let mut self_closing = false;

        loop {
            self.skip_spaces()?;

            match self.must_peek_byte()? {
                b'/' => {
                    self.discard(1);
                    self.expect_tag_end("expected '>' at the end of self-closing tag")?;
                    self_closing = true;
                    break;
                }
                b'>' => {
                    self.discard(1);
                    break;
                }
                _ => {}
            }

            let name = self.read_name("expected attribute name")?;
            self.skip_spaces()?;

            // Without '=' this is an attribute without a value.
            let mut value = Vec::new();
            if self.must_peek_byte()? == b'=' {
                self.discard(1);
                self.skip_spaces()?;
                value = self.read_attr_value()?;
            }

            attrs.push(Attribute { name, value });
        }

        Ok(StartElement {
            name,
            attrs: Attributes::new(attrs),
            self_closing,
        })
    }

    fn read_attr_value(&mut self) -> Step<Vec<u8>> {
        self.buf.clear();

        let quote = self.must_peek_byte()?;
        if quote == b'"' || quote == b'\'' {
            self.discard(1);
            self.must_read_until(quote)?;
            self.buf.pop();
        } else {
            self.must_read_while(is_value_byte)?;
        }

        Ok(self.buf.clone())
    }

    fn read_end_tag(&mut self) -> Step<EndElement> {
        self.discard(END_TAG_START.len());

        let name = self.read_name("expected name after </")?;
        self.skip_spaces()?;
        self.expect_tag_end("expected '>' at the end of end element")?;

        Ok(EndElement { name })
    }

    /// Reads a processing instruction. If it is an XML declaration with an
    /// encoding, switches the reader to this encoding.
    fn read_proc_inst(&mut self) -> Step<ProcInst> {
        self.discard(PROC_INST_START.len());

        let target = self.read_name("expected target name after <?")?;
        let target = target.as_bytes().to_vec();

        // The buffer still holds the target, so for `<?a?>` the end marker is
        // found right after it.
        self.must_read_until_suffix(PROC_INST_END)?;

        let mut inst = self.buf[target.len()..].to_vec();
        if target == TARGET_XML {
            inst = self.handle_proc_inst_encoding(inst);
        }

        Ok(ProcInst { target, inst })
    }

    /// Switches the reader to the declared encoding and replaces the
    /// declaration with "UTF-8".
    fn handle_proc_inst_encoding(&mut self, data: Vec<u8>) -> Vec<u8> {
        let Some((start, end)) = find_encoding(&data) else {
            return data;
        };
        let encoding = trim_quotes(&data[start..end]);

        if encoding.eq_ignore_ascii_case(b"utf-8") || encoding.eq_ignore_ascii_case(b"utf8") {
            return data;
        }

        // UTF-16 is already handled by the BOM check.
        let is_utf = encoding
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"utf"));
        if !is_utf && !self.set_encoding(encoding) {
            // This token is still returned, the next call gets the error.
            return data;
        }

        [&data[..start], b"\"UTF-8\"", &data[end..]].concat()
    }

    fn read_comment(&mut self) -> Step<Comment> {
        self.expect_prefix(COMMENT_START, "invalid sequence <!- not part of <!--")?;

        self.buf.clear();
        self.must_read_until_suffix(COMMENT_END)?;

        Ok(Comment {
            data: self.buf.clone(),
        })
    }

    fn read_cdata(&mut self) -> Step<Text> {
        self.expect_prefix(CDATA_START, "invalid sequence <![ not part of <![CDATA[")?;

        self.buf.clear();
        self.must_read_until_suffix(CDATA_END)?;

        Ok(Text {
            data: self.buf.clone(),
            cdata: true,
        })
    }

    fn read_doctype(&mut self) -> Step<Directive> {
        self.expect_prefix(
            DOCTYPE_START,
            "invalid sequence <! not part of <!DOCTYPE, <!--, or <![CDATA[",
        )?;

        self.buf.clear();
        let mut in_quote = None;
        let mut in_brackets = false;

        loop {
            let b = self.must_read_byte()?;

            match b {
                _ if in_quote == Some(b) => in_quote = None,
                _ if in_quote.is_some() => {}
                b'"' | b'\'' => in_quote = Some(b),
                b']' if !in_brackets => {
                    return Err(self.syntax_fault("unexpected ']' in directive"));
                }
                b']' => in_brackets = false,
                b'[' if in_brackets => {
                    return Err(self.syntax_fault("nested '[' in directive"));
                }
                b'[' => in_brackets = true,
                _ if in_brackets => {}
                b'<' => return Err(self.syntax_fault("unexpected '<' in directive")),
                b'>' => {
                    return Ok(Directive {
                        data: self.buf.clone(),
                    });
                }
                _ => {}
            }

            self.buf.push(b);
        }
    }

    /// Reads a name; leaves it in the buffer too.
    fn read_name(&mut self, expected: &str) -> Step<Name> {
        self.buf.clear();
        self.must_read_while(is_name_byte)?;

        if self.buf.is_empty() {
            return Err(self.syntax_fault(expected));
        }
        Ok(Name::from(self.buf.as_slice()))
    }

    fn expect_tag_end(&mut self, expected: &str) -> Step<()> {
        match self.must_read_byte()? {
            b'>' => Ok(()),
            b => Err(self.syntax_fault(&format!("{expected}, got {}", quote_byte(b)))),
        }
    }

    fn expect_prefix(&mut self, prefix: &[u8], mismatch: &str) -> Step<()> {
        if self.must_peek(prefix.len())? != prefix {
            return Err(self.syntax_fault(mismatch));
        }
        self.discard(prefix.len());
        Ok(())
    }

    fn skip_spaces(&mut self) -> Step<()> {
        loop {
            let b = self.must_fill_buf()?;
            let end = b.iter().position(|&c| !is_space(c));
            let len = end.unwrap_or(b.len());
            self.discard(len);

            if end.is_some() {
                return Ok(());
            }
        }
    }

    fn must_read_byte(&mut self) -> Step<u8> {
        let b = self.must_peek_byte()?;
        self.discard(1);
        Ok(b)
    }

    fn must_peek_byte(&mut self) -> Step<u8> {
        Ok(self.must_peek(1)?[0])
    }

    /// Reads bytes to the buffer up to the delimiter, inclusive.
    fn must_read_until(&mut self, delim: u8) -> Step<()> {
        loop {
            self.must_fill_buf()?;
            let b = self.r.buffered();
            let end = memchr::memchr(delim, b);
            let len = end.map_or(b.len(), |i| i + 1);
            self.buf.extend_from_slice(&b[..len]);
            self.discard(len);

            if end.is_some() {
                return Ok(());
            }
        }
    }

    /// Reads bytes until the buffer ends with `suffix`, which must end with
    /// '>', and removes the suffix.
    fn must_read_until_suffix(&mut self, suffix: &[u8]) -> Step<()> {
        loop {
            self.must_read_until(b'>')?;
            if self.buf.ends_with(suffix) {
                self.buf.truncate(self.buf.len() - suffix.len());
                return Ok(());
            }
        }
    }

    /// Reads bytes to the buffer while `pred` returns true.
    fn must_read_while(&mut self, pred: fn(u8) -> bool) -> Step<()> {
        loop {
            self.must_fill_buf()?;
            let b = self.r.buffered();
            let end = b.iter().position(|&c| !pred(c));
            let len = end.unwrap_or(b.len());
            self.buf.extend_from_slice(&b[..len]);
            self.discard(len);

            if end.is_some() {
                return Ok(());
            }
        }
    }

    fn must_peek(&mut self, n: usize) -> Step<&[u8]> {
        let line = self.line;
        self.r.peek(n).map_err(|err| must(err, line))
    }

    fn must_fill_buf(&mut self) -> Step<&[u8]> {
        let line = self.line;
        self.r.fill_buf().map_err(|err| must(err, line))
    }

    /// Skips `n` buffered bytes.
    fn discard(&mut self, n: usize) {
        let newlines = memchr::memchr_iter(b'\n', &self.r.buffered()[..n]).count();
        self.line += newlines as i64;
        self.r.consume(n);
    }

    fn syntax_fault(&self, msg: &str) -> Fault {
        Fault::Failed(syntax_error(msg, self.line))
    }
}

/// The end of the input is a syntax error in the middle of a token.
fn must(err: ReadError, line: i64) -> Fault {
    match err {
        ReadError::Eof => Fault::Failed(syntax_error("unexpected EOF", line)),
        err => err.into(),
    }
}

/// Finds the quoted value, with its quotes, of the last encoding declaration:
/// Go `(?s)^(.*encoding=)("[^"]+?"|'[^']+?')(.*)$`.
fn find_encoding(data: &[u8]) -> Option<(usize, usize)> {
    const PREFIX: &[u8] = b"encoding=";

    memmem::rfind_iter(data, PREFIX).find_map(|at| {
        let start = at + PREFIX.len();
        let quote = *data.get(start)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        let len = memchr::memchr(quote, &data[start + 1..])?;
        (len > 0).then_some((start, start + 1 + len + 1))
    })
}

/// Trims any mix of single and double quotes (Go `bytes.Trim(s, "\"'")`).
pub(crate) fn trim_quotes(mut data: &[u8]) -> &[u8] {
    while let [b'"' | b'\'', rest @ ..] = data {
        data = rest;
    }
    while let [rest @ .., b'"' | b'\''] = data {
        data = rest;
    }
    data
}

/// Reports whether a byte is valid in an unquoted attribute value.
/// See: <https://www.w3.org/TR/REC-html40/intro/sgmltut.html#h-3.2.2>
fn is_value_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'-')
}

fn is_name_byte(c: u8) -> bool {
    // All non-ASCII bytes are allowed in names.
    !c.is_ascii() || is_value_byte(c) || c == b'.'
}

pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\r' | b'\n' | b'\t')
}
