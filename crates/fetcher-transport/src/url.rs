//! Port of `fetcher/transport/url.go` and of the part of Go's `net/url` that
//! it needs. The `url` crate follows the WHATWG rules: it would normalize the
//! path of a storage URL, which is an object key, and reject some hosts.

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;
use std::net::IpAddr;

use imgproxy_base::errctx;

/// Go `url.Error`: a failure to parse a URL or to send a request to it.
#[derive(Debug)]
pub struct UrlError {
    pub op: &'static str,
    pub url: String,
    pub err: errctx::Error,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:?}: {}", self.op, self.url, self.err)
    }
}

impl StdError for UrlError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.err.inner())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Userinfo {
    pub username: String,
    pub password: Option<String>,
}

impl fmt::Display for Userinfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&escape(self.username.as_bytes(), Mode::UserPassword))?;
        if let Some(password) = &self.password {
            write!(f, ":{}", escape(password.as_bytes(), Mode::UserPassword))?;
        }
        Ok(())
    }
}

/// Go `url.URL`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Url {
    scheme: String,
    opaque: String,
    user: Option<Userinfo>,
    host: String,
    /// The path as it was in the parsed string.
    original_path: String,
    omit_host: bool,
    force_query: bool,
    raw_query: String,
    raw_fragment: String,
}

impl Url {
    /// Go `url.Parse`.
    pub fn parse(raw_url: &str) -> Result<Self, UrlError> {
        let (url, fragment) = raw_url.split_once('#').unwrap_or((raw_url, ""));

        let parsed = parse(url).and_then(|mut parsed| {
            unescape(fragment, Mode::Fragment)?;
            parsed.raw_fragment = fragment.to_owned();
            Ok(parsed)
        });

        parsed.map_err(|msg| UrlError {
            op: "parse",
            url: raw_url.to_owned(),
            err: errctx::Error::text(msg),
        })
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn user(&self) -> Option<&Userinfo> {
        self.user.as_ref()
    }

    /// The host with the port, if any.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The host without the port and the square brackets.
    pub fn hostname(&self) -> &str {
        if let Some((host, _)) = self
            .host
            .strip_prefix('[')
            .and_then(|host| host.rsplit_once(']'))
        {
            return host;
        }

        self.host
            .split_once(':')
            .map_or(&self.host, |(host, _)| host)
    }

    /// Go `URL.Port`: the port as it is spelled in the URL, or an empty string.
    pub(crate) fn port(&self) -> &str {
        let after_brackets = self.host.rsplit_once(']').map_or(&*self.host, |(_, s)| s);
        after_brackets.split_once(':').map_or("", |(_, port)| port)
    }

    /// The unescaped path. Bytes that are not UTF-8 are replaced.
    pub fn path(&self) -> String {
        lossy(unescape_unchecked(&self.original_path))
    }

    /// The path in the form in which it goes to the server.
    pub fn escaped_path(&self) -> Cow<'_, str> {
        encode(&self.original_path, Mode::Path)
    }

    pub fn raw_query(&self) -> &str {
        &self.raw_query
    }

    /// Returns the URL with another host, which can have a port.
    pub fn with_host(mut self, host: &str) -> Self {
        self.host = host.to_owned();
        self
    }

    /// Drops the colon of an empty port, as Go's `http.NewRequest` does.
    pub fn without_empty_port(mut self) -> Self {
        if self.host.ends_with(':') {
            self.host.pop();
        }
        self
    }

    /// Go `URL.IsAbs`.
    pub fn is_abs(&self) -> bool {
        !self.scheme.is_empty()
    }

    /// Go `URL.Parse`: parses a reference relative to this URL.
    pub fn join(&self, reference: &str) -> Result<Self, UrlError> {
        Ok(self.resolve_reference(Self::parse(reference)?))
    }

    /// Go `URL.ResolveReference`.
    fn resolve_reference(&self, mut url: Self) -> Self {
        let ref_is_abs = url.is_abs();
        if !ref_is_abs {
            url.scheme.clone_from(&self.scheme);
        }

        if ref_is_abs || !url.host.is_empty() || url.user.is_some() {
            url.original_path = resolve_path(&url.escaped_path(), "");
            return url;
        }

        if !url.opaque.is_empty() {
            return url;
        }

        if url.original_path.is_empty() {
            if !url.force_query && url.raw_query.is_empty() {
                url.raw_query.clone_from(&self.raw_query);
                if url.raw_fragment.is_empty() {
                    url.raw_fragment.clone_from(&self.raw_fragment);
                }
            }
            if !self.opaque.is_empty() {
                url.opaque.clone_from(&self.opaque);
                return url;
            }
        }

        url.host.clone_from(&self.host);
        url.user.clone_from(&self.user);
        url.original_path = resolve_path(&self.escaped_path(), &url.escaped_path());
        url
    }

    /// The URL for logs and errors (Go `http.stripPassword`).
    pub fn redacted(&self) -> String {
        let Some(user) = self.user.as_ref().filter(|u| u.password.is_some()) else {
            return self.to_string();
        };

        self.to_string()
            .replacen(&format!("{user}@"), &format!("{}:***@", user.username), 1)
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.scheme.is_empty() {
            write!(f, "{}:", self.scheme)?;
        }

        if !self.opaque.is_empty() {
            f.write_str(&self.opaque)?;
        } else {
            let mut path = self.escaped_path();
            let has_authority = !self.host.is_empty() || self.user.is_some();

            if has_authority || (!self.scheme.is_empty() && !self.omit_host && !path.is_empty()) {
                f.write_str("//")?;
                if let Some(user) = &self.user {
                    write!(f, "{user}@")?;
                }
                f.write_str(&escape(self.host.as_bytes(), Mode::Host))?;
            }

            if self.omit_host && !has_authority && path.starts_with("//") {
                f.write_str("%2F")?;
                path = path[1..].to_owned().into();
            }
            if !path.is_empty() && !path.starts_with('/') && !self.host.is_empty() {
                f.write_str("/")?;
            }
            f.write_str(&path)?;
        }

        if self.force_query || !self.raw_query.is_empty() {
            write!(f, "?{}", self.raw_query)?;
        }
        if !self.raw_fragment.is_empty() {
            write!(f, "#{}", encode(&self.raw_fragment, Mode::Fragment))?;
        }
        Ok(())
    }
}

type ParseResult<T> = Result<T, String>;

fn parse(raw_url: &str) -> ParseResult<Url> {
    if raw_url.bytes().any(|b| b.is_ascii_control()) {
        return Err("net/url: invalid control character in URL".into());
    }

    let mut url = Url::default();

    let (scheme, rest) = split_scheme(raw_url)?;
    url.scheme = scheme.to_ascii_lowercase();

    let mut rest = match rest.split_once('?') {
        Some((rest, "")) => {
            url.force_query = true;
            rest
        }
        Some((rest, query)) => {
            query.clone_into(&mut url.raw_query);
            rest
        }
        None => rest,
    };

    if !rest.starts_with('/') {
        if !url.scheme.is_empty() {
            rest.clone_into(&mut url.opaque);
            return Ok(url);
        }

        if rest.split('/').next().is_some_and(|s| s.contains(':')) {
            return Err("first path segment in URL cannot contain colon".into());
        }
    }

    if (!url.scheme.is_empty() || !rest.starts_with("///"))
        && let Some(authority) = rest.strip_prefix("//")
    {
        let (authority, path) = authority.split_at(authority.find('/').unwrap_or(authority.len()));
        (url.user, url.host) = parse_authority(&url.scheme, authority)?;
        rest = path;
    } else if !url.scheme.is_empty() && rest.starts_with('/') {
        url.omit_host = true;
    }

    unescape(rest, Mode::Path)?;
    rest.clone_into(&mut url.original_path);

    Ok(url)
}

fn split_scheme(url: &str) -> ParseResult<(&str, &str)> {
    let is_scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');

    match url.find(|c| !is_scheme_char(c)) {
        Some(0) if url.starts_with(':') => Err("missing protocol scheme".into()),
        Some(end)
            if url[end..].starts_with(':')
                && url.starts_with(|c: char| c.is_ascii_alphabetic()) =>
        {
            Ok((&url[..end], &url[end + 1..]))
        }
        _ => Ok(("", url)),
    }
}

fn parse_authority(scheme: &str, authority: &str) -> ParseResult<(Option<Userinfo>, String)> {
    let Some((userinfo, host)) = authority.rsplit_once('@') else {
        return Ok((None, parse_host(scheme, authority)?));
    };
    let host = parse_host(scheme, host)?;

    if !userinfo
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(c))
    {
        return Err("net/url: invalid userinfo".into());
    }

    let (username, password) = match userinfo.split_once(':') {
        Some((username, password)) => (username, Some(password)),
        None => (userinfo, None),
    };
    let unescape = |s| unescape(s, Mode::UserPassword).map(lossy);

    let user = Userinfo {
        username: unescape(username)?,
        password: password.map(unescape).transpose()?,
    };

    Ok((Some(user), host))
}

fn parse_host(scheme: &str, host: &str) -> ParseResult<String> {
    let check_port = |port: &str| {
        let is_valid = match port.strip_prefix(':') {
            Some(digits) => digits.bytes().all(|b| b.is_ascii_digit()),
            None => port.is_empty(),
        };
        is_valid
            .then_some(())
            .ok_or_else(|| format!("invalid port {port:?} after host"))
    };

    match host.rfind('[') {
        Some(0) => {
            let end = host.rfind(']').ok_or("missing ']' in host")?;
            let port = &host[end + 1..];
            check_port(port)?;

            let addr = parse_ip_literal(&host[1..end])?;
            Ok(format!("[{addr}]{port}"))
        }
        Some(_) => Err("invalid IP-literal".into()),
        None => {
            // Go is strict about extra colons for http and https only.
            let colon = if matches!(scheme, "http" | "https") {
                host.find(':')
            } else {
                host.rfind(':')
            };
            if let Some(colon) = colon {
                check_port(&host[colon..])?;
            }

            unescape(host, Mode::Host).map(lossy)
        }
    }
}

/// Only an IPv6 address, possibly with a zone, can be in square brackets.
fn parse_ip_literal(hostname: &str) -> ParseResult<String> {
    let (addr, zone) = hostname.split_at(hostname.find("%25").unwrap_or(hostname.len()));
    let addr = lossy(unescape(addr, Mode::Host)?);
    let zone = lossy(unescape(zone, Mode::Zone)?);

    match addr.parse::<IpAddr>() {
        Ok(IpAddr::V6(_)) if zone != "%" => Ok(addr + &zone),
        Ok(IpAddr::V4(_)) if zone.is_empty() => Err("invalid IP-literal".into()),
        _ => Err(format!(
            "invalid host: ParseAddr({:?}): unable to parse IP",
            addr + &zone
        )),
    }
}

/// Resolves the dot segments of `reference` relative to `base`.
fn resolve_path(base: &str, reference: &str) -> String {
    let full = if reference.is_empty() {
        base.to_owned()
    } else if reference.starts_with('/') {
        reference.to_owned()
    } else {
        format!(
            "{}{reference}",
            &base[..base.rfind('/').map_or(0, |i| i + 1)]
        )
    };

    if full.is_empty() {
        return full;
    }

    let mut dst = String::from("/");
    let mut first = true;
    let mut last = "";

    for elem in full.split('/') {
        last = elem;
        match elem {
            "." => first = false,
            ".." => {
                dst.truncate(dst[1..].rfind('/').map_or(1, |i| i + 1));
                first = dst.len() == 1;
            }
            _ => {
                if !first {
                    dst.push('/');
                }
                dst.push_str(elem);
                first = false;
            }
        }
    }

    if matches!(last, "." | "..") {
        dst.push('/');
    }

    // The first element of an absolute path is empty, which doubles the slash.
    if dst[1..].starts_with('/') {
        dst.remove(0);
    }
    dst
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Path,
    Host,
    Zone,
    UserPassword,
    Fragment,
}

fn should_escape(b: u8, mode: Mode) -> bool {
    let allowed: &[u8] = match mode {
        Mode::Path => b"$&+,/:;=@",
        Mode::Host | Mode::Zone => b"!\"$&'()*+,:;<=>[]",
        Mode::UserPassword => b"$&+,;=",
        Mode::Fragment => b"!$&()*+,/:;=?@",
    };

    !(b.is_ascii_alphanumeric() || b"-._~".contains(&b) || allowed.contains(&b))
}

/// Returns `s`, which has only valid escapes, as it is if nothing else has to be
/// escaped in it. Otherwise all of it is escaped anew.
fn encode(s: &str, mode: Mode) -> Cow<'_, str> {
    let is_encoded = s
        .bytes()
        .all(|b| b"!'()*[]%".contains(&b) || !should_escape(b, mode));

    if is_encoded {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(escape(&unescape_unchecked(s), mode))
    }
}

fn escape(s: &[u8], mode: Mode) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s {
        if should_escape(b, mode) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(b.into());
        }
    }
    out
}

fn unescape(s: &str, mode: Mode) -> ParseResult<Vec<u8>> {
    let is_host = matches!(mode, Mode::Host | Mode::Zone);
    let bytes = s.as_bytes();
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let escape = &bytes[i..bytes.len().min(i + 3)];
            let is_allowed = decode_escape(escape).is_some_and(|v| match mode {
                // In a host, only `%` itself and non-ASCII bytes can be escaped.
                Mode::Host => v == b'%' || v >= 0x80,
                Mode::Zone => matches!(v, b'%' | b' ') || !should_escape(v, Mode::Host),
                _ => true,
            });
            if !is_allowed {
                let escape = String::from_utf8_lossy(escape);
                return Err(format!("invalid URL escape {escape:?}"));
            }
            i += 3;
        } else {
            if is_host && b.is_ascii() && should_escape(b, mode) {
                let c = char::from(b).to_string();
                return Err(format!("invalid character {c:?} in host name"));
            }
            i += 1;
        }
    }

    Ok(unescape_unchecked(s))
}

/// Leaves invalid escapes as they are.
fn unescape_unchecked(s: &str) -> Vec<u8> {
    let mut rest = s.as_bytes();
    let mut out = Vec::with_capacity(rest.len());

    while let Some(&b) = rest.first() {
        if let Some(v) = rest.get(..3).and_then(decode_escape) {
            out.push(v);
            rest = &rest[3..];
        } else {
            out.push(b);
            rest = &rest[1..];
        }
    }

    out
}

/// Decodes `%XX`.
fn decode_escape(s: &[u8]) -> Option<u8> {
    let &[b'%', high, low] = s else {
        return None;
    };
    let digit = |b: u8| char::from(b).to_digit(16);

    Some((digit(high)? * 16 + digit(low)?) as u8)
}

fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

/// Prepares a source URL for parsing.
///
/// A URL of a storage can have a percent sign outside of an escape sequence,
/// and a hash or a question mark in the object key. They are escaped here so
/// that they become a part of the path; [`get_bucket_and_key`] reverts this.
pub fn escape_url(u: &str) -> Cow<'_, str> {
    if u.starts_with("http://") || u.starts_with("https://") {
        return Cow::Borrowed(u);
    }

    // The percent sign goes first, so that `%23` and `%3F` of the original URL
    // stay different from the ones that appear here.
    Cow::Owned(
        u.replace('%', "%25")
            .replace('?', "%3F")
            .replace('#', "%23"),
    )
}

/// Reverts [`escape_url`]: the percent sign goes last.
fn revert_escape(s: &str) -> String {
    s.replace("%23", "#")
        .replace("%3F", "?")
        .replace("%25", "%")
}

/// Extracts the bucket, the key and the query from the URL of an object.
/// The key and the query are the text of the original URL, without unescaping.
pub fn get_bucket_and_key(u: &Url, sep: &str) -> (String, String, String) {
    let bucket = revert_escape(&u.host);
    let key = revert_escape(u.original_path.trim_start_matches('/'));

    // The separator can be other than `?`, so the query is not in `raw_query`.
    if !sep.is_empty()
        && let Some((key, query)) = key.split_once(sep)
    {
        return (bucket, key.to_owned(), query.to_owned());
    }

    (bucket, key, String::new())
}

/// Returns the path of the source URL without the query and the fragment, or
/// an empty string if the URL is invalid.
pub fn source_path(u: &str, sep: &str) -> String {
    let Ok(url) = Url::parse(&escape_url(u)) else {
        return String::new();
    };

    if crate::is_url_scheme_http(&url) {
        return url.path();
    }

    get_bucket_and_key(&url, sep).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_paths() {
        for (name, url, sep, want) in [
            (
                "http with signed query",
                "http://origin/img.png?v=1.2&X-Amz-Signature=secret",
                "?",
                "/img.png",
            ),
            (
                "https with fragment and escaped chars",
                "https://h/a%20b.jpg#frag",
                "?",
                "/a b.jpg",
            ),
            (
                "s3 key with percent",
                "s3://bucket/50%off.jpg",
                "?",
                "50%off.jpg",
            ),
            (
                "local key with hash",
                "local:///photo#1.png",
                "?",
                "photo#1.png",
            ),
            (
                "s3 key with query",
                "s3://bucket/dir/img.png?X-Amz=secret",
                "?",
                "dir/img.png",
            ),
            (
                "s3 key with custom separator",
                "s3://bucket/dir/img.png@version",
                "@",
                "dir/img.png",
            ),
            (
                "http path with custom separator is not cut",
                "http://origin/dir/img.png@version",
                "@",
                "/dir/img.png@version",
            ),
            ("unparsable url", "http://[::1", "?", ""),
        ] {
            assert_eq!(source_path(url, sep), want, "{name}");
        }
    }

    #[test]
    fn bucket_and_key_keep_the_original_text() {
        for (url, sep, bucket, key, query) in [
            ("s3://b/k?v=1", "?", "b", "k", "v=1"),
            ("s3://b/k?v=1", "", "b", "k?v=1", ""),
            (
                "s3://b/a/../k%2F%20 é.png",
                "?",
                "b",
                "a/../k%2F%20 é.png",
                "",
            ),
            ("s3://b//k", "?", "b", "k", ""),
            ("s3://b%3Fx/k", "?", "b?x", "k", ""),
            ("local:///a#b", "?", "", "a#b", ""),
        ] {
            let parsed = Url::parse(&escape_url(url)).unwrap();
            assert_eq!(
                get_bucket_and_key(&parsed, sep),
                (bucket.into(), key.into(), query.into()),
                "{url}"
            );
        }
    }

    #[test]
    fn escaped_paths() {
        for (path, escaped) in [
            ("/a/../b", "/a/../b"),
            ("/a%2fb", "/a%2fb"),
            ("/a b", "/a%20b"),
            ("/a|b%2f", "/a%7Cb/"),
            ("/é*!", "/%C3%A9%2A%21"),
            ("/(*)", "/(*)"),
            ("/\\", "/%5C"),
        ] {
            let url = Url::parse(&format!("http://h{path}")).unwrap();
            assert_eq!(url.escaped_path(), escaped, "{path}");
        }
    }

    #[test]
    fn invalid_urls() {
        for (url, message) in [
            ("http://[::1", r#"parse "http://[::1": missing ']' in host"#),
            (
                "http://h/%zz",
                r#"parse "http://h/%zz": invalid URL escape "%zz""#,
            ),
            (
                "http://a:b/",
                r#"parse "http://a:b/": invalid port ":b" after host"#,
            ),
            (
                "http://a b/",
                r#"parse "http://a b/": invalid character " " in host name"#,
            ),
            (
                "http://%41/",
                r#"parse "http://%41/": invalid URL escape "%41""#,
            ),
            (
                "http://[127.0.0.1]/",
                r#"parse "http://[127.0.0.1]/": invalid IP-literal"#,
            ),
            (
                "http://us er@h/",
                r#"parse "http://us er@h/": net/url: invalid userinfo"#,
            ),
            (
                "s3://b%3Fx/k",
                r#"parse "s3://b%3Fx/k": invalid URL escape "%3F""#,
            ),
            (":x", r#"parse ":x": missing protocol scheme"#),
        ] {
            assert_eq!(Url::parse(url).unwrap_err().to_string(), message);
        }
    }

    /// The expected values come from the Go implementation.
    #[test]
    fn strings() {
        for (url, expected) in [
            ("local:///", "local:///"),
            ("local://", "local:"),
            ("local:/a", "local:/a"),
            ("local://///a", "local://///a"),
            ("http://h?x", "http://h?x"),
            ("http://h/?", "http://h/?"),
            ("a:b", "a:b"),
            ("http://é/", "http://%C3%A9/"),
        ] {
            assert_eq!(Url::parse(url).unwrap().to_string(), expected, "{url}");
        }
    }

    /// The cases of RFC 3986, section 5.4, as in Go's `url_test.go`.
    #[test]
    fn references() {
        let base = Url::parse("http://a/b/c/d;p?q").unwrap();
        for (reference, expected) in [
            ("g:h", "g:h"),
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("g?y#s", "http://a/b/c/g?y#s"),
            (";x", "http://a/b/c/;x"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("/../g", "http://a/g"),
            ("g..", "http://a/b/c/g.."),
            ("./../g", "http://a/b/g"),
            ("g;x=1/../y", "http://a/b/c/y"),
            ("https://u:p@h:1/x/../y", "https://u:p@h:1/y"),
            ("local:///x", "local:///x"),
            ("/a//b/../c", "http://a/a//c"),
            ("a|b", "http://a/b/c/a%7Cb"),
            ("#a b", "http://a/b/c/d;p?q#a%20b"),
            ("http:x", "http:x"),
            ("//h/%2e%2e/x", "http://h/%2e%2e/x"),
            ("?", "http://a/b/c/d;p?"),
        ] {
            let url = base.join(reference).unwrap();
            assert_eq!(url.to_string(), expected, "{reference}");
        }
    }

    #[test]
    fn password_is_redacted() {
        for (url, expected) in [
            ("http://u:p%40@h/x?q", "http://u:***@h/x?q"),
            ("http://u@h/x", "http://u@h/x"),
            ("http://h", "http://h"),
        ] {
            assert_eq!(Url::parse(url).unwrap().redacted(), expected);
        }
    }

    #[test]
    fn hostnames() {
        for (url, host, hostname) in [
            ("http://h:80/", "h:80", "h"),
            ("http://h/", "h", "h"),
            ("http://h:/", "h", "h"),
            ("http://[::1]:80/", "[::1]:80", "::1"),
            ("http://[::1]/", "[::1]", "::1"),
            ("http://[fe80::1%25en0]/", "[fe80::1%en0]", "fe80::1%en0"),
        ] {
            let url = Url::parse(url).unwrap().without_empty_port();
            assert_eq!((url.host(), url.hostname()), (host, hostname));
        }
    }
}
