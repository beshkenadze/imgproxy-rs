use std::fmt;

/// The name of an element or an attribute, with the optional namespace prefix.
///
/// Go keeps names as strings that can hold any bytes, and so does this type:
/// the parser does not check that the input is valid UTF-8.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(Vec<u8>);

impl Name {
    /// Returns the namespace prefix and the local name.
    pub fn split(&self) -> (&[u8], &[u8]) {
        match memchr::memchr(b':', &self.0) {
            Some(ind) => (&self.0[..ind], &self.0[ind + 1..]),
            None => (b"", &self.0),
        }
    }

    pub fn space(&self) -> &[u8] {
        self.split().0
    }

    pub fn local(&self) -> &[u8] {
        self.split().1
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl AsRef<[u8]> for Name {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<Vec<u8>> for Name {
    fn from(name: Vec<u8>) -> Self {
        Self(name)
    }
}

impl From<&[u8]> for Name {
    fn from(name: &[u8]) -> Self {
        Self(name.to_vec())
    }
}

impl From<&str> for Name {
    fn from(name: &str) -> Self {
        Self(name.as_bytes().to_vec())
    }
}

impl PartialEq<str> for Name {
    fn eq(&self, other: &str) -> bool {
        self.0 == other.as_bytes()
    }
}

impl PartialEq<&str> for Name {
    fn eq(&self, other: &&str) -> bool {
        self == *other
    }
}

/// Invalid UTF-8 is replaced with U+FFFD; use [`Name::as_bytes`] for output.
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.0))
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.0.escape_ascii())
    }
}
