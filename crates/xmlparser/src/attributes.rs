use std::cmp::Ordering;
use std::collections::HashSet;

use crate::Name;

/// A single XML attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: Name,
    pub value: Vec<u8>,
}

/// An ordered collection of XML attributes.
///
/// Go keeps a slice for the order and a map for the lookup, and they diverge
/// when a tag repeats an attribute: every duplicate is written back, but only
/// the last one can be found by name. `Entry::indexed` marks the attribute
/// that the Go map points to; there is at most one for a name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attributes {
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    attr: Attribute,
    indexed: bool,
}

impl Attributes {
    pub fn new(attrs: Vec<Attribute>) -> Self {
        let mut seen = HashSet::with_capacity(attrs.len());
        let indexed: Vec<bool> = attrs
            .iter()
            .rev()
            .map(|attr| seen.insert(&attr.name))
            .collect();

        Self {
            entries: attrs
                .into_iter()
                .zip(indexed.into_iter().rev())
                .map(|(attr, indexed)| Entry { attr, indexed })
                .collect(),
        }
    }

    fn position(&self, name: &[u8]) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.indexed && e.attr.name.as_bytes() == name)
    }

    /// Returns the value of the attribute with the given name.
    pub fn get(&self, name: impl AsRef<[u8]>) -> Option<&[u8]> {
        self.position(name.as_ref())
            .map(|i| self.entries[i].attr.value.as_slice())
    }

    /// Sets the value of the attribute; appends the attribute if there is none.
    pub fn set(&mut self, name: impl Into<Name>, value: impl Into<Vec<u8>>) {
        let name = name.into();
        let value = value.into();

        match self.position(name.as_bytes()) {
            Some(i) => self.entries[i].attr.value = value,
            None => self.entries.push(Entry {
                attr: Attribute { name, value },
                indexed: true,
            }),
        }
    }

    /// Removes the attribute with the given name.
    pub fn delete(&mut self, name: impl AsRef<[u8]>) {
        if let Some(i) = self.position(name.as_ref()) {
            self.entries.remove(i);
        }
    }

    pub fn has(&self, name: impl AsRef<[u8]>) -> bool {
        self.position(name.as_ref()).is_some()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Attribute> {
        self.entries.iter().map(|e| &e.attr)
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut Vec<u8>> {
        self.entries.iter_mut().map(|e| &mut e.attr.value)
    }

    /// Removes all attributes that do not satisfy the predicate.
    pub fn filter(&mut self, mut pred: impl FnMut(&Attribute) -> bool) {
        let removed: HashSet<Name> = self
            .entries
            .extract_if(.., |e| !pred(&e.attr))
            .map(|e| e.attr.name)
            .collect();

        // Go deletes the name from the map even if the map points to another
        // attribute with the same name, which stays in the slice.
        if !removed.is_empty() {
            for entry in &mut self.entries {
                entry.indexed &= !removed.contains(&entry.attr.name);
            }
        }
    }

    /// Sorts the attributes. The sort is stable; Go's is not, so there the
    /// order of the attributes that compare equal is unspecified.
    pub fn sort(&mut self, mut cmp: impl FnMut(&Attribute, &Attribute) -> Ordering) {
        self.entries.sort_by(|a, b| cmp(&a.attr, &b.attr));
    }
}
