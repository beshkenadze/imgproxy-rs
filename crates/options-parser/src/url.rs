use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use imgproxy_base::errctx::Result;
use regex::Captures;

use crate::Parser;
use crate::errors::new_invalid_url_error;

const URL_TOKEN_PLAIN: &str = "plain";

/// Go `base64.RawURLEncoding`: no padding, and non-zero trailing bits are fine.
const RAW_URL_ENCODING: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone),
);

impl Parser {
    fn preprocess_url(&self, mut url: String) -> String {
        for repl in &self.config.url_replacements {
            url = repl
                .regexp
                .replace_all(&url, |caps: &Captures<'_>| expand(&repl.replacement, caps))
                .into_owned();
        }

        if url.starts_with(&self.config.base_url) {
            return url;
        }

        format!("{}{url}", self.config.base_url)
    }

    fn decode_base64_url(&self, mut parts: &[&str]) -> Result<(String, String)> {
        if parts.len() > 1 && self.config.base64_url_includes_filename {
            parts = &parts[..parts.len() - 1];
        }

        let encoded = parts.concat();
        let (url, format) = split_format(&encoded, '.')?;

        let url = decode_base64(url)
            .ok_or_else(|| new_invalid_url_error(format!("Invalid url encoding: {encoded}")))?;

        Ok((self.preprocess_url(url_to_utf8(&url)), format))
    }

    fn decode_plain_url(&self, parts: &[&str]) -> Result<(String, String)> {
        let encoded = parts.join("/");
        let (url, format) = split_format(&encoded, '@')?;

        let url = path_unescape(url)
            .ok_or_else(|| new_invalid_url_error(format!("Invalid url encoding: {encoded}")))?;

        Ok((self.preprocess_url(url_to_utf8(&url)), format))
    }

    /// Decodes the path parts that follow the processing options. Returns the
    /// source image URL and the requested extension, empty if there is none.
    pub fn decode_url(&self, parts: &[&str]) -> Result<(String, String)> {
        match parts {
            [] => Err(new_invalid_url_error("Image URL is empty")),
            [token, url @ ..] if *token == URL_TOKEN_PLAIN && !url.is_empty() => {
                self.decode_plain_url(url)
            }
            _ => self.decode_base64_url(parts),
        }
    }
}

fn split_format(encoded: &str, separator: char) -> Result<(&str, String)> {
    let (url, format) = encoded.split_once(separator).unwrap_or((encoded, ""));

    if url.is_empty() {
        return Err(new_invalid_url_error("Image URL is empty"));
    }

    if format.contains(separator) {
        return Err(new_invalid_url_error(format!(
            "Multiple formats are specified: {encoded}"
        )));
    }

    Ok((url, format.to_owned()))
}

/// Decodes URL-safe base64 with optional padding.
pub(crate) fn decode_base64(encoded: &str) -> Option<Vec<u8>> {
    // Go skips line breaks inside of the data.
    let data = encoded.trim_end_matches('=').replace(['\r', '\n'], "");
    RAW_URL_ENCODING.decode(data).ok()
}

/// Go `url.PathUnescape`: `None` if a `%` is not followed by two hex digits.
pub(crate) fn path_unescape(s: &str) -> Option<Vec<u8>> {
    let mut chunks = s.split('%');
    let mut out = chunks.next().unwrap_or_default().as_bytes().to_vec();

    for chunk in chunks {
        let &[hi, lo, ref rest @ ..] = chunk.as_bytes() else {
            return None;
        };
        let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);

        out.push(digit(hi)? << 4 | digit(lo)?);
        out.extend_from_slice(rest);
    }

    Some(out)
}

/// A Go string holds any bytes, a Rust one does not. The bytes that are not
/// UTF-8 are percent-encoded, which is how an HTTP client sends them.
fn url_to_utf8(url: &[u8]) -> String {
    let mut out = String::with_capacity(url.len());

    for chunk in url.utf8_chunks() {
        out.push_str(chunk.valid());
        for b in chunk.invalid() {
            out.push_str(&format!("%{b:02X}"));
        }
    }

    out
}

/// Go `Regexp.expand`. The `regex` crate has the same syntax, but it drops a
/// malformed `${...}`, which Go keeps, and reads `$01` as `$1`.
fn expand(mut template: &str, caps: &Captures<'_>) -> String {
    let mut out = String::new();

    while let Some((before, after)) = template.split_once('$') {
        out.push_str(before);
        template = after;

        if let Some(rest) = after.strip_prefix('$') {
            out.push('$');
            template = rest;
        } else if let Some((name, rest)) = extract_group_name(after) {
            let group = if name.bytes().all(|b| b.is_ascii_digit())
                && (name.len() == 1 || !name.starts_with('0'))
            {
                name.parse().ok().and_then(|i| caps.get(i))
            } else {
                caps.name(name)
            };
            out.push_str(group.map_or("", |m| m.as_str()));
            template = rest;
        } else {
            out.push('$');
        }
    }

    out.push_str(template);
    out
}

/// Splits a leading `name` or `{name}` off `s`.
fn extract_group_name(s: &str) -> Option<(&str, &str)> {
    let braced = s.strip_prefix('{');
    let s = braced.unwrap_or(s);

    let end = s
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(s.len());
    let (name, rest) = s.split_at(end);

    if name.is_empty() {
        return None;
    }

    let rest = if braced.is_some() {
        rest.strip_prefix('}')?
    } else {
        rest
    };

    Some((name, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    /// The expectations come from Go `Regexp.ReplaceAllString`.
    #[test]
    fn expands_like_go() {
        let re = Regex::new("^s://([^/]*)/(?P<name>[^/]*)").unwrap();

        for (template, expected) in [
            ("$1", "a"),
            ("${1}x", "ax"),
            ("$1x", ""),
            ("$1/$2", "a/b"),
            ("$0!", "s://a/b!"),
            ("$name", "b"),
            ("${name}", "b"),
            ("$3", ""),
            ("$01", ""),
            ("$$1", "$1"),
            ("$", "$"),
            ("a$", "a$"),
            ("$-1", "$-1"),
            ("${a-b}", "${a-b}"),
            ("${1", "${1"),
            ("${}", "${}"),
            ("$é", ""),
            ("$99999999999999999999", ""),
        ] {
            let got = re.replace_all("s://a/b", |caps: &Captures<'_>| expand(template, caps));
            assert_eq!(got, expected, "{template}");
        }
    }

    #[test]
    fn non_utf8_bytes_stay_escaped() {
        assert_eq!(url_to_utf8(b"http://x/\xe9\xc3\xa9"), "http://x/%E9é");
    }
}
