//! The document tree.
//!
//! Go walks the tree with recursion, which its growable stacks allow at any
//! depth. A Rust thread would overflow its stack on a deeply nested document,
//! so everything here, including the drop, uses explicit stacks.

use std::io::{self, Read, Write};
use std::{mem, slice, vec};

use imgproxy_base::errctx::{Error, Result};

use crate::entities::{EntityMap, replace_entities};
use crate::tokens::{write_end_tag, write_start_tag};
use crate::{Attributes, Decoder, Name, Token};

/// An XML element with its attributes and child tokens.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub name: Name,
    pub attrs: Attributes,
    pub children: Vec<Token>,
}

impl Node {
    /// Removes all children that do not satisfy the predicate.
    pub fn filter_children(&mut self, pred: impl FnMut(&Token) -> bool) {
        self.children.retain(pred);
    }

    /// Returns the children that are nodes.
    pub fn child_nodes(&self) -> impl Iterator<Item = &Node> {
        self.children.iter().filter_map(|child| match child {
            Token::Node(node) => Some(node),
            _ => None,
        })
    }

    /// Removes all child nodes that do not satisfy the predicate; keeps the
    /// children of other types.
    pub fn filter_child_nodes(&mut self, mut pred: impl FnMut(&mut Node) -> bool) {
        self.children.retain_mut(|child| match child {
            Token::Node(node) => pred(node),
            _ => true,
        });
    }

    /// Writes the XML representation of the node and its children.
    pub fn write_to(&self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        let mut open: Vec<(&Node, slice::Iter<Token>)> = Vec::new();
        let mut next = Some(self);

        loop {
            if let Some(node) = next.take() {
                let self_closing = node.children.is_empty();
                // The document itself has no name, only children.
                if !node.name.is_empty() {
                    write_start_tag(w, &node.name, &node.attrs, self_closing)?;
                }
                if !self_closing {
                    open.push((node, node.children.iter()));
                }
            }

            let Some((node, children)) = open.last_mut() else {
                return Ok(());
            };
            match children.next() {
                Some(Token::Node(child)) => next = Some(child),
                Some(child) => child.write_to(w)?,
                None => {
                    if !node.name.is_empty() {
                        write_end_tag(w, &node.name)?;
                    }
                    open.pop();
                }
            }
        }
    }

    /// Replaces the entities in the attributes and texts of the node and its
    /// descendants. Text that has markup after the replacement is parsed, and
    /// the resulting children take its place; they are not processed again.
    pub(crate) fn replace_entities(&mut self, em: &EntityMap) -> Result<()> {
        let mut result = Ok(());
        let mut parents = Vec::new();
        let mut current = Frame::open(mem::take(self), em);

        loop {
            match current.rest.next() {
                // After an error, only put the tree back together.
                Some(token) if result.is_err() => current.children.push(token),

                Some(Token::Node(node)) => {
                    parents.push(mem::replace(&mut current, Frame::open(node, em)));
                }

                Some(Token::Text(mut text)) if !text.cdata => {
                    text.data = replace_entities(&text.data, em).into_owned();

                    if !text.data.contains(&b'<') {
                        current.children.push(Token::Text(text));
                        continue;
                    }
                    match parse_nodes(text.data.as_slice()) {
                        Ok(mut nodes) => current.children.append(&mut nodes),
                        Err(err) => {
                            result = Err(err);
                            current.children.push(Token::Text(text));
                        }
                    }
                }

                Some(token) => current.children.push(token),

                None => {
                    let Some(parent) = parents.pop() else {
                        *self = current.close();
                        return result;
                    };
                    let node = mem::replace(&mut current, parent).close();
                    current.children.push(Token::Node(node));
                }
            }
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let mut tokens = mem::take(&mut self.children);
        while let Some(token) = tokens.pop() {
            if let Token::Node(mut node) = token {
                tokens.append(&mut node.children);
            }
        }
    }
}

/// A node in the middle of the entity replacement.
struct Frame {
    node: Node,
    rest: vec::IntoIter<Token>,
    children: Vec<Token>,
}

impl Frame {
    fn open(mut node: Node, em: &EntityMap) -> Self {
        for value in node.attrs.values_mut() {
            if let std::borrow::Cow::Owned(replaced) = replace_entities(value, em) {
                *value = replaced;
            }
        }

        let children = mem::take(&mut node.children);
        Self {
            node,
            children: Vec::with_capacity(children.len()),
            rest: children.into_iter(),
        }
    }

    fn close(mut self) -> Node {
        self.node.children = self.children;
        self.node
    }
}

/// Parses XML into a list of top-level tokens. Elements that are still open
/// at the end of the input are closed without an error.
pub(crate) fn parse_nodes(r: impl Read) -> Result<Vec<Token>> {
    let mut dec = Decoder::new(r);
    let mut top = Vec::new();
    let mut open: Vec<Node> = Vec::new();

    while let Some(token) = dec.token()? {
        let child = match token {
            Token::StartElement(start) => {
                let node = Node {
                    name: start.name,
                    attrs: start.attrs,
                    children: Vec::new(),
                };
                if !start.self_closing {
                    open.push(node);
                    continue;
                }
                Token::Node(node)
            }

            Token::EndElement(end) => {
                let Some(node) = open.pop() else {
                    return Err(Error::text(format!(
                        "malformed XML: unexpected closing tag </{}> while no elements are opened",
                        end.name,
                    )));
                };
                if node.name != end.name {
                    return Err(Error::text(format!(
                        "malformed XML: unexpected closing tag </{}> for opened <{}> element",
                        end.name, node.name,
                    )));
                }
                Token::Node(node)
            }

            token => token,
        };

        siblings(&mut open, &mut top).push(child);
    }

    while let Some(node) = open.pop() {
        siblings(&mut open, &mut top).push(Token::Node(node));
    }

    Ok(top)
}

/// The children of the innermost open element, or the top-level tokens.
fn siblings<'a>(open: &'a mut [Node], top: &'a mut Vec<Token>) -> &'a mut Vec<Token> {
    open.last_mut().map_or(top, |node| &mut node.children)
}
