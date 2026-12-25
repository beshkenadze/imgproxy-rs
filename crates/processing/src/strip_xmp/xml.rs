//! The parts of Go's `encoding/xml` (strict mode) that `go-xmp` depends on.

use std::rc::Rc;

use super::name_tables::{FIRST, SECOND, Table};

/// Go has no limit; it exists here because a thread stack does not grow.
pub(super) const MAX_DEPTH: usize = 512;

const XML_URL: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Name {
    /// Shared by all names of a namespace: a packet can have one long URI and many names.
    pub space: Rc<str>,
    pub local: String,
}

impl Name {
    pub fn local(local: impl Into<String>) -> Self {
        Self {
            space: Rc::default(),
            local: local.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Attr {
    pub name: Name,
    pub value: String,
}

/// `value` is the last text token of the element, trimmed, as in `go-xmp`.
#[derive(Clone, Debug, Default)]
pub(super) struct Element {
    pub name: Name,
    pub attrs: Vec<Attr>,
    pub value: String,
    pub children: Vec<Element>,
}

/// Parses the first element of `data`. What follows it is ignored.
/// Returns `None` where Go returns an error.
pub(super) fn parse(data: &[u8]) -> Option<Element> {
    let mut parser = Parser {
        data,
        pos: 0,
        namespaces: Vec::new(),
    };

    loop {
        match parser.token()? {
            Token::Start {
                name,
                attrs,
                self_closing,
            } => return parser.element(name, attrs, self_closing, 1),
            Token::End(_) => return None,
            Token::Text(_) | Token::Other => {}
        }
    }
}

enum Token {
    Start {
        name: Name,
        attrs: Vec<Attr>,
        self_closing: bool,
    },
    End(Name),
    Text(String),
    Other,
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
    /// Prefix and URI of the declarations in scope, the innermost one last.
    namespaces: Vec<(String, Rc<str>)>,
}

impl Parser<'_> {
    fn element(
        &mut self,
        raw_name: Name,
        mut attrs: Vec<Attr>,
        self_closing: bool,
        depth: usize,
    ) -> Option<Element> {
        if depth > MAX_DEPTH {
            return None;
        }

        let scope = self.namespaces.len();

        for attr in &attrs {
            if &*attr.name.space == "xmlns" {
                self.namespaces
                    .push((attr.name.local.clone(), attr.value.as_str().into()));
            } else if attr.name.space.is_empty() && attr.name.local == "xmlns" {
                self.namespaces
                    .push((String::new(), attr.value.as_str().into()));
            }
        }

        let mut name = raw_name.clone();
        self.translate(&mut name, true);
        for attr in &mut attrs {
            self.translate(&mut attr.name, false);
        }

        let mut element = Element {
            name,
            attrs,
            ..Default::default()
        };

        let mut closed = self_closing;
        while !closed {
            match self.token()? {
                Token::Start {
                    name,
                    attrs,
                    self_closing,
                } => {
                    let child = self.element(name, attrs, self_closing, depth + 1)?;
                    element.children.push(child);
                }
                Token::End(name) if name == raw_name => closed = true,
                Token::End(_) => return None,
                Token::Text(text) => element.value = text.trim().to_owned(),
                Token::Other => {}
            }
        }

        self.namespaces.truncate(scope);

        Some(element)
    }

    fn translate(&self, name: &mut Name, is_element: bool) {
        if &*name.space == "xmlns" || (name.space.is_empty() && !is_element) {
            return;
        }

        if &*name.space == "xml" {
            name.space = XML_URL.into();
        } else if name.space.is_empty() && name.local == "xmlns" {
            return;
        }

        if let Some((_, uri)) = self
            .namespaces
            .iter()
            .rev()
            .find(|(prefix, _)| **prefix == *name.space)
        {
            name.space = Rc::clone(uri);
        }
    }

    fn token(&mut self) -> Option<Token> {
        if self.peek()? != b'<' {
            return self.text(None).map(Token::Text);
        }
        self.pos += 1;

        match self.peek()? {
            b'/' => {
                self.pos += 1;
                let name = self.ns_name()?;
                self.skip_space();
                (self.next()? == b'>').then_some(Token::End(name))
            }
            b'?' => {
                self.pos += 1;
                self.proc_inst()
            }
            b'!' => {
                self.pos += 1;
                self.markup_declaration()
            }
            _ => self.start_element(),
        }
    }

    fn start_element(&mut self) -> Option<Token> {
        let name = self.ns_name()?;
        let mut attrs = Vec::new();

        loop {
            self.skip_space();

            match self.peek()? {
                b'/' => {
                    self.pos += 1;
                    return (self.next()? == b'>').then_some(Token::Start {
                        name,
                        attrs,
                        self_closing: true,
                    });
                }
                b'>' => {
                    self.pos += 1;
                    return Some(Token::Start {
                        name,
                        attrs,
                        self_closing: false,
                    });
                }
                _ => {}
            }

            let name = self.ns_name()?;
            self.skip_space();
            if self.next()? != b'=' {
                return None;
            }
            self.skip_space();

            let quote = self.next()?;
            if quote != b'"' && quote != b'\'' {
                return None;
            }
            let value = self.text(Some(quote))?;

            attrs.push(Attr { name, value });
        }
    }

    fn proc_inst(&mut self) -> Option<Token> {
        let target = self.name()?;
        self.skip_space();
        let content = self.take_until(b"?>")?;

        if target == "xml" {
            let content = String::from_utf8_lossy(content);

            let version = proc_inst_param("version", &content);
            if !version.is_empty() && version != "1.0" {
                return None;
            }

            let encoding = proc_inst_param("encoding", &content);
            if !encoding.is_empty() && !encoding.eq_ignore_ascii_case("utf-8") {
                return None;
            }
        }

        Some(Token::Other)
    }

    /// Comments, CDATA sections and directives.
    fn markup_declaration(&mut self) -> Option<Token> {
        match self.next()? {
            b'-' => {
                if self.next()? != b'-' {
                    return None;
                }
                self.take_until(b"--")?;
                (self.next()? == b'>').then_some(Token::Other)
            }
            b'[' => {
                if !self.data[self.pos..].starts_with(b"CDATA[") {
                    return None;
                }
                self.pos += b"CDATA[".len();

                let content = self.take_until(b"]]>")?;
                let mut text = Vec::with_capacity(content.len());
                for (i, &b) in content.iter().enumerate() {
                    push_text_byte(&mut text, i.checked_sub(1).map(|i| content[i]), b);
                }
                checked_text(text).map(Token::Text)
            }
            _ => {
                self.directive()?;
                Some(Token::Other)
            }
        }
    }

    /// `<!DOCTYPE ...>` and the like. Quoted angle brackets do not count for nesting.
    fn directive(&mut self) -> Option<()> {
        let mut quote = None;
        let mut depth = 0i64;

        loop {
            let b = self.next()?;

            match quote {
                Some(q) if q == b => quote = None,
                Some(_) => {}
                None => match b {
                    b'>' if depth == 0 => return Some(()),
                    b'>' => depth -= 1,
                    b'\'' | b'"' => quote = Some(b),
                    b'<' if self.data[self.pos..].starts_with(b"!--") => {
                        self.pos += 3;
                        self.take_until(b"-->")?;
                    }
                    b'<' => depth += 1,
                    _ => {}
                },
            }
        }
    }

    /// Reads character data up to the next `<`, or an attribute value up to
    /// and including its closing quote.
    fn text(&mut self, quote: Option<u8>) -> Option<String> {
        let mut text = Vec::new();
        // The raw bytes since the last entity: an entity cannot be a part of `]]>` or `\r\n`.
        let mut start = self.pos;

        loop {
            let Some(b) = self.peek() else {
                if quote.is_some() {
                    return None;
                }
                break;
            };

            if b == b'<' {
                if quote.is_some() {
                    return None;
                }
                break;
            }

            self.pos += 1;

            if quote == Some(b) {
                break;
            }

            let raw = &self.data[start..self.pos];

            if quote.is_none() && raw.ends_with(b"]]>") {
                return None;
            }

            if b == b'&' {
                let mut buf = [0; 4];
                text.extend_from_slice(self.entity()?.encode_utf8(&mut buf).as_bytes());
                start = self.pos;
                continue;
            }

            push_text_byte(&mut text, raw.iter().rev().nth(1).copied(), b);
        }

        checked_text(text)
    }

    fn entity(&mut self) -> Option<char> {
        let len = self.data[self.pos..].iter().position(|&b| b == b';')?;
        let name = &self.data[self.pos..self.pos + len];
        self.pos += len + 1;

        let (digits, radix) = match name {
            b"lt" => return Some('<'),
            b"gt" => return Some('>'),
            b"amp" => return Some('&'),
            b"apos" => return Some('\''),
            b"quot" => return Some('"'),
            [b'#', b'x', digits @ ..] => (digits, 16),
            [b'#', digits @ ..] => (digits, 10),
            _ => return None,
        };

        // `from_str_radix` accepts a leading sign.
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }

        let code = u64::from_str_radix(std::str::from_utf8(digits).ok()?, radix).ok()?;
        if code > u64::from(u32::from(char::MAX)) {
            return None;
        }

        // Go converts a surrogate to U+FFFD.
        Some(char::from_u32(code as u32).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn ns_name(&mut self) -> Option<Name> {
        let name = self.name()?;

        if name.matches(':').count() > 1 {
            return None;
        }

        Some(match name.split_once(':') {
            Some((space, local)) if !space.is_empty() && !local.is_empty() => Name {
                space: space.into(),
                local: local.to_owned(),
            },
            _ => Name::local(name),
        })
    }

    fn name(&mut self) -> Option<String> {
        let rest = &self.data[self.pos..];
        let len = rest.iter().position(|&b| {
            b.is_ascii() && !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b':' | b'.' | b'-')
        })?;
        let name = std::str::from_utf8(&rest[..len]).ok()?;
        self.pos += len;

        is_name(name).then(|| name.to_owned())
    }

    fn take_until(&mut self, end: &[u8]) -> Option<&[u8]> {
        let rest = &self.data[self.pos..];
        let len = rest.windows(end.len()).position(|w| w == end)?;
        self.pos += len + end.len();

        Some(&rest[..len])
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.pos += 1;
        }
    }
}

/// Rewrites `\r` and `\r\n` into `\n`.
fn push_text_byte(text: &mut Vec<u8>, previous: Option<u8>, b: u8) {
    match b {
        b'\r' => text.push(b'\n'),
        b'\n' if previous == Some(b'\r') => {}
        _ => text.push(b),
    }
}

fn checked_text(text: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(text).ok()?;

    text.chars()
        .all(|c| {
            matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
        })
        .then_some(text)
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();

    chars.next().is_some_and(|c| is_in(FIRST, c))
        && chars.all(|c| is_in(FIRST, c) || is_in(SECOND, c))
}

fn is_in(table: &Table, c: char) -> bool {
    let Ok(c) = u16::try_from(u32::from(c)) else {
        return false;
    };
    let index = table.partition_point(|&(_, last, _)| last < c);

    table
        .get(index)
        .is_some_and(|&(first, _, step)| c >= first && (c - first).is_multiple_of(step))
}

fn proc_inst_param<'a>(param: &str, content: &'a str) -> &'a str {
    let param = format!("{param}=");
    let mut rest = content;

    while let Some(pos) = rest.find(&param) {
        rest = &rest[pos + param.len()..];

        let Some(quote) = rest.chars().next() else {
            break;
        };
        rest = &rest[quote.len_utf8()..];

        if quote == '\'' || quote == '"' {
            return rest.find(quote).map_or("", |end| &rest[..end]);
        }
    }

    ""
}

/// Writes elements as Go's `xml.Encoder` does: no element is self-closed,
/// and a name that still has its URI gets a generated declaration.
#[derive(Default)]
pub(super) struct Writer {
    pub out: String,
    /// Prefix and URI of the generated attribute namespaces in scope.
    prefixes: Vec<(String, String)>,
    seq: u64,
}

impl Writer {
    pub fn element(&mut self, element: &Element) {
        let scope = self.prefixes.len();

        self.out.push('<');
        self.out.push_str(&element.name.local);

        if !element.name.space.is_empty() {
            self.out.push_str(" xmlns=\"");
            self.escape(&element.name.space);
            self.out.push('"');
        }

        for attr in &element.attrs {
            self.out.push(' ');
            if !attr.name.space.is_empty() {
                let prefix = self.attr_prefix(&attr.name.space);
                self.out.push_str(&prefix);
                self.out.push(':');
            }
            self.out.push_str(&attr.name.local);
            self.out.push_str("=\"");
            self.escape(&attr.value);
            self.out.push('"');
        }

        self.out.push('>');
        self.escape(&element.value);

        for child in &element.children {
            self.element(child);
        }

        self.out.push_str("</");
        self.out.push_str(&element.name.local);
        self.out.push('>');

        self.prefixes.truncate(scope);
    }

    fn attr_prefix(&mut self, uri: &str) -> String {
        if let Some((prefix, _)) = self.prefixes.iter().find(|(_, u)| u == uri) {
            return prefix.clone();
        }

        if uri == XML_URL {
            return "xml".to_owned();
        }

        let trimmed = uri.trim_end_matches('/');
        let last = trimmed.rsplit('/').next().unwrap_or_default();

        let mut prefix = if is_name(last) && !last.contains(':') {
            last.to_owned()
        } else {
            "_".to_owned()
        };

        if prefix
            .get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case("xml"))
        {
            prefix.insert(0, '_');
        }

        if self.is_prefix_taken(&prefix) {
            prefix = loop {
                self.seq += 1;
                let candidate = format!("{prefix}_{}", self.seq);
                if !self.is_prefix_taken(&candidate) {
                    break candidate;
                }
            };
        }

        self.out.push_str("xmlns:");
        self.out.push_str(&prefix);
        self.out.push_str("=\"");
        self.escape(uri);
        self.out.push_str("\" ");

        self.prefixes.push((prefix.clone(), uri.to_owned()));

        prefix
    }

    fn is_prefix_taken(&self, prefix: &str) -> bool {
        self.prefixes.iter().any(|(p, _)| p == prefix)
    }

    fn escape(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '"' => self.out.push_str("&#34;"),
                '\'' => self.out.push_str("&#39;"),
                '&' => self.out.push_str("&amp;"),
                '<' => self.out.push_str("&lt;"),
                '>' => self.out.push_str("&gt;"),
                '\t' => self.out.push_str("&#x9;"),
                '\n' => self.out.push_str("&#xA;"),
                '\r' => self.out.push_str("&#xD;"),
                _ => self.out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_a_namespace_share_its_uri() {
        let root = parse(br#"<a xmlns:p="urn:p"><p:x p:k="1"/><p:y/></a>"#).unwrap();
        let [x, y] = root.children.as_slice() else {
            panic!("{root:?}");
        };

        assert_eq!(&*x.name.space, "urn:p");
        assert!(Rc::ptr_eq(&x.name.space, &y.name.space));
        assert!(Rc::ptr_eq(&x.name.space, &x.attrs[0].name.space));
    }

    /// The numbers are what `testdata/xmp-gen/nametables` prints, which asks
    /// the Go decoder about every character.
    #[test]
    fn name_characters_match_go() {
        let count = |prefix: &str| {
            ('\0'..=char::MAX)
                .filter(|c| is_name(&format!("{prefix}{c}")))
                .count()
        };

        assert_eq!(count(""), 34516);
        assert_eq!(count("a"), 35122);
    }
}
