//! Port of the Go `xmlparser` package: a lenient XML tokenizer and a document
//! tree that writes the input back unchanged except for the quotes of the
//! attribute values and empty elements.
//!
//! Names, values and texts are bytes: like Go, the parser does not require
//! valid UTF-8 and passes invalid sequences through.

mod attributes;
mod charset;
mod decoder;
mod document;
mod entities;
mod errors;
mod name;
mod node;
mod reader;
mod tokens;

pub use attributes::{Attribute, Attributes};
pub use decoder::Decoder;
pub use document::Document;
pub use entities::{EntityMap, parse_entity_map, replace_entities};
pub use errors::SyntaxError;
pub use name::Name;
pub use node::Node;
pub use tokens::{Comment, Directive, EndElement, ProcInst, StartElement, Text, Token};
