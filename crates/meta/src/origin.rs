use std::borrow::Cow;
use std::net::Ipv6Addr;

/// Extracts the origin (scheme + host) from a URL for metadata purposes.
///
/// Returns an empty string for an invalid URL, and `://` for a URL without a
/// scheme and a host, as Go does.
pub fn url_origin(full_url: &str) -> String {
    match parse(full_url) {
        Some((scheme, host)) => format!("{scheme}://{host}"),
        None => String::new(),
    }
}

// What follows is the part of Go's `net/url.Parse` that decides on the scheme,
// the host and the validity of the URL. The `url` crate follows the WHATWG
// rules and normalizes the host, so its result would differ.

fn parse(raw_url: &str) -> Option<(String, Cow<'_, str>)> {
    let (url, fragment) = raw_url.split_once('#').unwrap_or((raw_url, ""));

    if url.bytes().any(|b| b.is_ascii_control()) || !valid_escapes(fragment) {
        return None;
    }

    let (scheme, rest) = split_scheme(url)?;
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.split_once('?').map_or(rest, |(rest, _)| rest);

    if !rest.starts_with('/') {
        if !scheme.is_empty() {
            return Some((scheme, "".into()));
        }

        // A relative URL cannot have a colon in its first path segment.
        let segment = rest.split('/').next().unwrap_or_default();
        if segment.contains(':') {
            return None;
        }
    }

    let mut host = Cow::Borrowed("");
    let mut path = rest;

    if (!scheme.is_empty() || !rest.starts_with("///"))
        && let Some(rest) = rest.strip_prefix("//")
    {
        let (authority, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        host = parse_authority(&scheme, authority)?;
        path = tail;
    }

    valid_escapes(path).then_some((scheme, host))
}

/// The scheme is empty if the URL does not start with a valid one.
fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let end = url.find(|c: char| !c.is_ascii_alphanumeric() && !"+-.".contains(c));

    match end {
        Some(end) if url[end..].starts_with(':') => {
            if end == 0 {
                return None;
            }
            if url.starts_with(|c: char| c.is_ascii_alphabetic()) {
                return Some((&url[..end], &url[end + 1..]));
            }
            Some(("", url))
        }
        _ => Some(("", url)),
    }
}

fn parse_authority<'a>(scheme: &str, authority: &'a str) -> Option<Cow<'a, str>> {
    match authority.rsplit_once('@') {
        None => parse_host(scheme, authority),
        Some((userinfo, host)) => {
            let host = parse_host(scheme, host)?;
            let valid_chars = userinfo
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(c));

            (valid_chars && valid_escapes(userinfo)).then_some(host)
        }
    }
}

fn parse_host<'a>(scheme: &str, host: &'a str) -> Option<Cow<'a, str>> {
    match host.rfind('[') {
        Some(0) => {
            let end = host.rfind(']')?;
            let port = &host[end + 1..];
            let addr = parse_ip_literal(&host[1..end])?;

            valid_optional_port(port).then(|| format!("[{addr}]{port}").into())
        }
        Some(_) => None,
        None => {
            // Go is strict about extra colons for http and https only.
            let colon = if matches!(scheme, "http" | "https") {
                host.find(':')
            } else {
                host.rfind(':')
            };
            if colon.is_some_and(|i| !valid_optional_port(&host[i..])) {
                return None;
            }

            unescape_host(host)
        }
    }
}

/// Only an IPv6 address, possibly with a zone, can be in square brackets.
fn parse_ip_literal(hostname: &str) -> Option<String> {
    let (addr, zone) = match hostname.find("%25") {
        Some(i) => (&hostname[..i], Some(unescape_zone(&hostname[i..])?)),
        None => (hostname, None),
    };

    addr.parse::<Ipv6Addr>().ok()?;

    match zone {
        // The zone starts with the unescaped percent sign and cannot be empty.
        Some(zone) if zone.len() < 2 => None,
        Some(zone) => Some(format!("{addr}{zone}")),
        None => Some(addr.to_owned()),
    }
}

fn valid_optional_port(port: &str) -> bool {
    match port.strip_prefix(':') {
        Some(digits) => digits.bytes().all(|b| b.is_ascii_digit()),
        None => port.is_empty(),
    }
}

fn is_host_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-_.~!$&'()*+,;=:[]<>\"".contains(&b)
}

/// In a host, only `%` itself and non-ASCII bytes can be escaped.
fn unescape_host(s: &str) -> Option<Cow<'_, str>> {
    unescape(s, |b| b == b'%' || b >= 0x80)
}

/// A zone can also escape a space and the bytes that need no escape.
fn unescape_zone(s: &str) -> Option<Cow<'_, str>> {
    unescape(s, |b| b == b'%' || b == b' ' || is_host_byte(b))
}

fn unescape(s: &str, can_be_escaped: impl Fn(u8) -> bool) -> Option<Cow<'_, str>> {
    if !valid_escapes(s) {
        return None;
    }

    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let b = u8::from_str_radix(&s[i + 1..i + 3], 16).ok()?;
            if !can_be_escaped(b) {
                return None;
            }
            out.push(b);
            i += 3;
        } else {
            if b.is_ascii() && !is_host_byte(b) {
                return None;
            }
            out.push(b);
            i += 1;
        }
    }

    // Go strings can hold any bytes, here invalid UTF-8 gets replaced.
    Some(String::from_utf8_lossy(&out).into_owned().into())
}

/// Reports whether every `%` starts a valid escape sequence.
fn valid_escapes(s: &str) -> bool {
    s.split('%').skip(1).all(|part| {
        let part = part.as_bytes();
        part.len() >= 2 && part[..2].iter().all(u8::is_ascii_hexdigit)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected values come from the Go implementation.
    #[test]
    fn url_origins() {
        for (url, expected) in [
            ("http://example.com/image.jpg", "http://example.com"),
            ("HTTPS://Example.com:443/a?b#c", "https://Example.com:443"),
            (
                "http://user:p%40ss@example.com:8080",
                "http://example.com:8080",
            ),
            ("http://us er@example.com/", ""),
            ("s3://bucket/key", "s3://bucket"),
            ("local:///path/image.jpg", "local://"),
            ("local:/path/image.jpg", "local://"),
            ("mailto:user@example.com", "mailto://"),
            ("/path/image.jpg", "://"),
            ("path/image.jpg", "://"),
            ("//example.com/image.jpg", "://example.com"),
            ("///example.com/image.jpg", "://"),
            ("", "://"),
            ("*", "://"),
            ("http://example.com?a=/%zz", "http://example.com"),
            ("http://example.com/%zz", ""),
            ("http://example.com/#%zz", ""),
            ("http://example.com/a\nb", ""),
            ("http://example.com/a b", "http://example.com"),
            ("http://exa mple.com/", ""),
            ("http://ex%41mple.com/", ""),
            ("http://%D0%BF.com/", "http://п.com"),
            ("http://п.com/", "http://п.com"),
            ("http://a%25b/", "http://a%b"),
            ("http://example.com:port/", ""),
            ("http://example.com:/", "http://example.com:"),
            ("http://a:1:2/", ""),
            ("mongodb://a:1:2/", "mongodb://a:1:2"),
            ("http://[::1]:80/", "http://[::1]:80"),
            ("http://[fe80::1%25en0]/", "http://[fe80::1%en0]"),
            ("http://[fe80::1%25]/", ""),
            ("http://[127.0.0.1]/", ""),
            ("http://[::1/", ""),
            ("http://a[::1]/", ""),
            (":foo", ""),
            ("1http://foo", ""),
            ("1http/foo:bar", "://"),
            ("cache_object:foo/bar", ""),
        ] {
            assert_eq!(url_origin(url), expected, "{url:?}");
        }
    }
}
