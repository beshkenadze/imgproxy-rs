use imgproxy_base::errctx::Result;
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::Type;
use imgproxy_options::Options;
use imgproxy_xmlparser::{Document, Name, Node, Token};

use crate::Config;
use crate::errors::new_sanitize_error;
use crate::href::{HREF_SCHEMES, IMAGE_HREF_SCHEMES, is_safe_href};
use crate::html;

const HREF: &[u8] = b"href";

/// The attributes that animations must not change: that can turn a safe link
/// into a `javascript:` one.
const ANIMATION_TARGET_ATTRS: [&[u8]; 2] = [HREF, b"src"];

#[derive(Clone, Debug)]
pub struct Processor {
    config: Config,
}

impl Processor {
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    /// Sanitizes `data` if it is an SVG image. Returns a clone of `data` if
    /// there is nothing to do.
    ///
    /// Reads `data` with the blocking reader: call it on a blocking thread.
    pub fn process(&self, _o: &Options, data: &ImageData) -> Result<ImageData> {
        if data.format() != Type::Svg || !self.config.sanitize {
            return Ok(data.clone());
        }

        sanitize(data).map_err(new_sanitize_error)
    }
}

fn sanitize(data: &ImageData) -> Result<ImageData> {
    let mut doc = Document::new(data.reader())?;

    // The checks below must see the values that a consumer of the document
    // would see.
    doc.replace_entities()?;

    // The entities are expanded, so the DOCTYPE is not needed any more. Without
    // it, attacks like "Billion laughs" are not possible.
    doc.filter_children(|child| !matches!(child, Token::Directive(_)));

    sanitize_children(&mut doc);

    let mut buf = Vec::new();
    doc.write_to(&mut buf)?;

    Ok(ImageData::from_bytes_with_format(Type::Svg, buf))
}

/// Sanitizes the descendants of `root`. Go recurses here; a deeply nested
/// document would overflow the stack of a Rust thread.
fn sanitize_children(root: &mut Node) {
    let mut parents = vec![root];

    while let Some(parent) = parents.pop() {
        parent.filter_child_nodes(sanitize_element);
        parents.extend(parent.children.iter_mut().filter_map(|child| match child {
            Token::Node(node) => Some(node),
            _ => None,
        }));
    }
}

/// Sanitizes the attributes of the element. Returns `false` if the element has
/// to be removed.
fn sanitize_element(el: &mut Node) -> bool {
    if matches!(el.name.local(), b"script" | b"iframe" | b"form") || is_unsafe_animation(el) {
        return false;
    }

    let Node { name, attrs, .. } = el;
    let tag_name = name.local();

    attrs.filter(|attr| !is_event_attr(attr.name.local()));

    attrs.filter(|attr| {
        attr.name.local() != HREF
            || match tag_name {
                // <use> can import external content, so it can only refer to
                // the same document.
                b"use" => attr.value.is_empty() || attr.value[0] == b'#',
                b"image" => is_safe_href(&attr.value, IMAGE_HREF_SCHEMES),
                _ => is_safe_href(&attr.value, HREF_SCHEMES),
            }
    });

    true
}

fn is_event_attr(name: &[u8]) -> bool {
    name.get(..2)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"on"))
}

/// Whether the element is an animation of a link or of an event handler. The
/// animated value is not inspected.
fn is_unsafe_animation(el: &Node) -> bool {
    if !matches!(el.name.local(), b"animate" | b"set") {
        return false;
    }

    let Some(target) = el.attrs.get("attributeName") else {
        return false;
    };

    // The parser keeps the character references, but consumers decode them.
    let target = html::unescape(&String::from_utf8_lossy(target));
    let target = Name::from(target.trim());
    let local = target.local();

    is_event_attr(local)
        || ANIMATION_TARGET_ATTRS
            .iter()
            .any(|attr| local.eq_ignore_ascii_case(attr))
}
