use std::io::{self, Write};

use crate::decoder::is_space;
use crate::{Attributes, Name, Node};

/// A token of the [`Decoder`](crate::Decoder) or a child of a [`Node`].
///
/// The decoder never returns `Node`; a document tree never holds
/// `StartElement` and `EndElement`.
#[derive(Debug, PartialEq, Eq)]
pub enum Token {
    StartElement(StartElement),
    EndElement(EndElement),
    Directive(Directive),
    Comment(Comment),
    ProcInst(ProcInst),
    Text(Text),
    Node(Node),
}

impl Token {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        match self {
            Token::StartElement(t) => t.write_to(w),
            Token::EndElement(t) => t.write_to(w),
            Token::Directive(t) => t.write_to(w),
            Token::Comment(t) => t.write_to(w),
            Token::ProcInst(t) => t.write_to(w),
            Token::Text(t) => t.write_to(w),
            Token::Node(t) => t.write_to(w),
        }
    }
}

/// A start element, e.g. `<tag>` or `<tag/>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartElement {
    pub name: Name,
    pub attrs: Attributes,
    pub self_closing: bool,
}

impl StartElement {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        write_start_tag(w, &self.name, &self.attrs, self.self_closing)
    }
}

pub(crate) fn write_start_tag(
    w: &mut (impl Write + ?Sized),
    name: &Name,
    attrs: &Attributes,
    self_closing: bool,
) -> io::Result<()> {
    w.write_all(b"<")?;
    w.write_all(name.as_bytes())?;

    // Go ignores this error as well.
    let _ = write_attrs(w, attrs);

    w.write_all(if self_closing { b"/>" } else { b">" })
}

fn write_attrs(w: &mut (impl Write + ?Sized), attrs: &Attributes) -> io::Result<()> {
    for attr in attrs.iter() {
        w.write_all(b" ")?;
        w.write_all(attr.name.as_bytes())?;
        w.write_all(b"=")?;

        let has_double = attr.value.contains(&b'"');
        let has_single = attr.value.contains(&b'\'');
        let quote: &[u8] = if has_double && !has_single {
            b"'"
        } else {
            b"\""
        };

        w.write_all(quote)?;
        if has_double && has_single {
            for (i, part) in attr.value.split(|&c| c == b'"').enumerate() {
                if i > 0 {
                    w.write_all(b"&quot;")?;
                }
                w.write_all(part)?;
            }
        } else {
            w.write_all(&attr.value)?;
        }
        w.write_all(quote)?;
    }

    Ok(())
}

/// An end element, e.g. `</tag>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndElement {
    pub name: Name,
}

impl EndElement {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        write_end_tag(w, &self.name)
    }
}

pub(crate) fn write_end_tag(w: &mut (impl Write + ?Sized), name: &Name) -> io::Result<()> {
    w.write_all(b"</")?;
    w.write_all(name.as_bytes())?;
    w.write_all(b">")
}

/// A DOCTYPE directive; `data` is everything between `<!DOCTYPE` and `>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    pub data: Vec<u8>,
}

impl Directive {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        w.write_all(b"<!DOCTYPE")?;
        w.write_all(&self.data)?;
        w.write_all(b">")
    }
}

/// A comment, e.g. `<!-- comment -->`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub data: Vec<u8>,
}

impl Comment {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        w.write_all(b"<!--")?;
        w.write_all(&self.data)?;
        w.write_all(b"-->")
    }
}

/// A processing instruction, e.g. `<?xml version="1.0"?>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInst {
    pub target: Vec<u8>,
    pub inst: Vec<u8>,
}

impl ProcInst {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        w.write_all(b"<?")?;
        w.write_all(&self.target)?;
        if self.inst.first().is_some_and(|&c| !is_space(c)) {
            w.write_all(b" ")?;
        }
        w.write_all(&self.inst)?;
        w.write_all(b"?>")
    }
}

/// Plain text or a CDATA section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub data: Vec<u8>,
    pub cdata: bool,
}

impl Text {
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        if self.cdata {
            w.write_all(b"<![CDATA[")?;
        }
        w.write_all(&self.data)?;
        if self.cdata {
            w.write_all(b"]]>")?;
        }
        Ok(())
    }
}
