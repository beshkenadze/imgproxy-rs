//! Go `html.UnescapeString`. The sanitizer must see the same values as in Go,
//! so its quirks are kept.

use crate::entities::ENTITIES;

const LONGEST_ENTITY_WITHOUT_SEMICOLON: usize = 6;

/// What browsers show for the references to 0x80..=0x9F, by Windows-1252.
static REPLACEMENTS: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

pub(crate) fn unescape(mut s: &str) -> String {
    let mut out = String::with_capacity(s.len());

    while let Some(start) = s.find('&') {
        out.push_str(&s[..start]);
        s = &s[start..];

        let len = if let Some((c, len)) = numeric_reference(s.as_bytes()) {
            out.push(c);
            len
        } else if let Some((text, len)) = named_reference(s) {
            out.push_str(text);
            len
        } else {
            out.push('&');
            1
        };
        s = &s[len..];
    }

    out.push_str(s);
    out
}

/// Returns the character and the length of the reference at the start of `s`.
fn numeric_reference(s: &[u8]) -> Option<(char, usize)> {
    if s.len() <= 3 || s[1] != b'#' {
        return None;
    }

    let (radix, digits) = match s[2] {
        b'x' | b'X' => (16, 3),
        _ => (10, 2),
    };

    // Go counts in an int32, which wraps.
    let mut code = 0i32;
    let mut len = digits;
    while let Some(digit) = s.get(len).and_then(|&c| char::from(c).to_digit(radix)) {
        code = code.wrapping_mul(radix as i32).wrapping_add(digit as i32);
        len += 1;
    }
    if s.get(len) == Some(&b';') {
        len += 1;
    }

    // Go's test for a reference without digits also rejects `&#6`, and lets
    // `&#x;` through.
    if len <= 3 {
        return None;
    }

    let c = match code {
        0x80..=0x9F => REPLACEMENTS[code as usize - 0x80],
        0 => char::REPLACEMENT_CHARACTER,
        _ => char::from_u32(code as u32).unwrap_or(char::REPLACEMENT_CHARACTER),
    };
    Some((c, len))
}

/// Returns the text and the length of the reference at the start of `s`.
fn named_reference(s: &str) -> Option<(&'static str, usize)> {
    let name = &s[1..];
    let mut len = name.bytes().take_while(u8::is_ascii_alphanumeric).count();
    if name[len..].starts_with(';') {
        len += 1;
    }

    if let Some(text) = lookup(&name[..len]) {
        return Some((text, len + 1));
    }

    // Some entities do not need a semicolon: `&ampfoo` is `&foo`.
    let max_len = len.saturating_sub(1).min(LONGEST_ENTITY_WITHOUT_SEMICOLON);
    (2..=max_len)
        .rev()
        .find_map(|len| lookup(&name[..len]).map(|text| (text, len + 1)))
}

fn lookup(name: &str) -> Option<&'static str> {
    let i = ENTITIES
        .binary_search_by_key(&name, |&(name, _)| name)
        .ok()?;
    Some(ENTITIES[i].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_are_sorted() {
        assert!(ENTITIES.is_sorted_by(|a, b| a.0 < b.0));
    }

    /// The expected values are the output of Go.
    #[test]
    fn unescape_like_go() {
        for (s, expected) in [
            ("", ""),
            ("plain", "plain"),
            ("&amp; &gt; &lt;", "& > <"),
            ("&notit;", "¬it;"),
            ("&notin;", "∉"),
            ("&ampfoo", "&foo"),
            ("&colon;", ":"),
            ("&colon", "&colon"),
            ("&NotEqualTilde;", "\u{2242}\u{338}"),
            ("&zzz;", "&zzz;"),
            ("&&amp;&", "&&&"),
            ("a&;b", "a&;b"),
            ("é&eacute;é", "ééé"),
            ("&#65;&#x41;&#X41;", "AAA"),
            ("&#65&#x41z", "AAz"),
            ("&#6", "&#6"),
            ("&#6é", "&#6é"),
            ("&#x;", "\u{FFFD}"),
            ("&#;a", "&#;a"),
            ("&#xé", "&#xé"),
            ("&#0;&#xD800;&#x110000;", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            ("&#x80;&#159;", "€Ÿ"),
            ("&#x100000041;", "A"),
        ] {
            assert_eq!(unescape(s), expected, "{s:?}");
        }
    }
}
