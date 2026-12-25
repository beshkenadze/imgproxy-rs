use std::io::Read;
use std::ops::{Deref, DerefMut};

use imgproxy_base::errctx::Result;

use crate::entities::parse_entity_map;
use crate::node::parse_nodes;
use crate::{Attributes, Name, Node};

/// An XML document: an unnamed [`Node`] with the top-level tokens as its
/// children.
#[derive(Debug, PartialEq, Eq)]
pub struct Document(Node);

impl Document {
    pub fn new(r: impl Read) -> Result<Self> {
        Ok(Self(Node {
            name: Name::default(),
            attrs: Attributes::default(),
            children: parse_nodes(r)?,
        }))
    }

    /// Replaces the entities that the DOCTYPE declares.
    ///
    /// Entities are replaced only once to avoid attacks like the "Billion
    /// Laughs" XML entity expansion attack.
    pub fn replace_entities(&mut self) -> Result<()> {
        match parse_entity_map(&self.children) {
            Some(em) => self.0.replace_entities(&em),
            None => Ok(()),
        }
    }
}

impl Deref for Document {
    type Target = Node;

    fn deref(&self) -> &Node {
        &self.0
    }
}

impl DerefMut for Document {
    fn deref_mut(&mut self) -> &mut Node {
        &mut self.0
    }
}
