use crate::html;

/// The schemes allowed in `href` and `xlink:href` of the elements in general.
pub(crate) const HREF_SCHEMES: &[&str] = &["http", "https"];

/// `<image>` can also embed its data.
pub(crate) const IMAGE_HREF_SCHEMES: &[&str] = &["http", "https", "data"];

/// Decodes the entities and strips what browsers strip before they parse a URL:
/// tab, LF and CR anywhere, control characters and spaces at the ends. Without
/// this, `java&#9;script:` would look like a relative reference.
fn normalize_href(value: &[u8]) -> String {
    let mut decoded = html::unescape(&String::from_utf8_lossy(value));
    decoded.retain(|c| !matches!(c, '\t' | '\n' | '\r'));
    decoded.trim_matches(|c| c <= ' ').to_owned()
}

/// The URI scheme that `url` starts with: `https` for `https://example.com`.
fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let is_valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+.-".contains(&c));
    is_valid.then_some(scheme)
}

/// Whether the value is empty, a fragment, a relative reference, or has one of
/// the allowed schemes.
pub(crate) fn is_safe_href(value: &[u8], allowed_schemes: &[&str]) -> bool {
    scheme(&normalize_href(value)).is_none_or(|scheme| {
        allowed_schemes
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_href() {
        for (name, value, schemes, expected) in [
            ("empty", "", HREF_SCHEMES, true),
            ("fragment", "#test", HREF_SCHEMES, true),
            ("fragment with colon", "#a:b", HREF_SCHEMES, true),
            ("relative path", "foo/bar.svg", HREF_SCHEMES, true),
            ("relative path with colon", "foo/a:b", HREF_SCHEMES, true),
            (
                "absolute path relative url",
                "/foo/bar.svg",
                HREF_SCHEMES,
                true,
            ),
            ("protocol-relative", "//evil.com/x", HREF_SCHEMES, true),
            ("https allowed", "https://example.com", HREF_SCHEMES, true),
            ("http allowed", "http://example.com", HREF_SCHEMES, true),
            ("http uppercase", "HTTP://example.com", HREF_SCHEMES, true),
            (
                "javascript rejected",
                "javascript:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "javascript uppercase",
                "JavaScript:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "javascript mixed case",
                "jAvAsCriPt:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "leading newline",
                "\njavascript:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "vbscript rejected",
                "vbscript:msgbox(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "data rejected for generic",
                "data:text/html,<script>alert(1)</script>",
                HREF_SCHEMES,
                false,
            ),
            (
                "mailto rejected",
                "mailto:test@example.com",
                HREF_SCHEMES,
                false,
            ),
            (
                "ftp rejected",
                "ftp://example.com/file",
                HREF_SCHEMES,
                false,
            ),
            (
                "numeric entity scheme",
                "jav&#97;script:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "hex numeric entity scheme",
                "jav&#x61;script:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "named entity colon",
                "javascript&colon;alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "tab entity in scheme",
                "java&#9;script:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "LF entity in scheme",
                "java&#10;script:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "CR entity in scheme",
                "java&#13;script:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "hex tab entity in scheme",
                "java&#x09;script:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "hex LF entity in scheme",
                "jav&#x0A;ascript:alert(1)",
                IMAGE_HREF_SCHEMES,
                false,
            ),
            (
                "leading tab entity",
                "&#9;javascript:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "leading control char",
                "\x01javascript:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "literal tab in scheme",
                "java\tscript:alert(1)",
                HREF_SCHEMES,
                false,
            ),
            (
                "tab entity in relative path",
                "foo&#9;/bar.svg",
                HREF_SCHEMES,
                true,
            ),
            (
                "data allowed for image",
                "data:image/png;base64,AAAA",
                IMAGE_HREF_SCHEMES,
                true,
            ),
            (
                "javascript still rejected for image",
                "javascript:alert(1)",
                IMAGE_HREF_SCHEMES,
                false,
            ),
        ] {
            assert_eq!(is_safe_href(value.as_bytes(), schemes), expected, "{name}");
        }
    }
}
