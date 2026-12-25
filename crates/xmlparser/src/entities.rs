use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use memchr::{memchr, memmem};
use regex::bytes::Regex;

use crate::Token;
use crate::decoder::{COMMENT_START, trim_quotes};

/// Entity names and their replacements.
pub type EntityMap = HashMap<Vec<u8>, Vec<u8>>;

// Go's `\s` does not match \v, unlike the one of the regex crate.
static ENTITY_DECL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?-u)<!ENTITY[\t\n\x0C\r ]+([^\t\n\x0C\r ]+)[\t\n\x0C\r ]+("[^"]+"|'[^']+')[\t\n\x0C\r ]*>"#,
    )
    .expect("the pattern is valid")
});

static ENTITY_COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(?s-u)<!--.*?-->").expect("the pattern is valid"));

/// Extracts the entity declarations of the first DOCTYPE directive in `nodes`.
/// Returns `None` if there are none.
pub fn parse_entity_map(nodes: &[Token]) -> Option<EntityMap> {
    let doctype = nodes.iter().find_map(|node| match node {
        Token::Directive(directive) => Some(directive),
        _ => None,
    })?;

    let start = memchr(b'[', &doctype.data)?;
    let mut data = Cow::Borrowed(&doctype.data[start..]);

    // Remove comments to avoid false positives.
    if memmem::find(&data, COMMENT_START).is_some() {
        data = Cow::Owned(ENTITY_COMMENT_RE.replace_all(&data, &b""[..]).into_owned());
    }

    let em: EntityMap = ENTITY_DECL_RE
        .captures_iter(&data)
        .map(|captures| (captures[1].to_vec(), trim_quotes(&captures[2]).to_vec()))
        .collect();

    (!em.is_empty()).then_some(em)
}

/// Replaces the entities of `em` in `data`. Entities that are not in the map
/// stay unchanged, and the replacements are not expanded again.
pub fn replace_entities<'a>(mut data: &'a [u8], em: &EntityMap) -> Cow<'a, [u8]> {
    let mut replaced: Option<Vec<u8>> = None;
    let mut search_from = 0;

    while let Some(start) = memchr(b'&', &data[search_from..]) {
        let start = search_from + start;
        let Some(len) = memchr(b';', &data[start..]) else {
            break;
        };
        let end = start + len;

        if let Some(value) = em.get(&data[start + 1..end]) {
            let out = replaced.get_or_insert_with(|| Vec::with_capacity(data.len()));
            out.extend_from_slice(&data[..start]);
            out.extend_from_slice(value);

            data = &data[end + 1..];
            search_from = 0;
        } else {
            search_from = end + 1;
        }
    }

    match replaced {
        Some(mut out) => {
            out.extend_from_slice(data);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(data),
    }
}
