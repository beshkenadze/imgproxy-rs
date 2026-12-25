//! The part of Go `net/url` that the OTLP settings depend on.

use std::net::Ipv6Addr;

/// Go `url.URL`. Unlike there, the path keeps its encoding.
#[derive(Debug, PartialEq)]
pub(crate) struct Url<'a> {
    raw: &'a str,
    pub scheme: String,
    pub host: &'a str,
    pub path: &'a str,
}

impl<'a> Url<'a> {
    /// Go `url.Parse`: `localhost:4317` has the scheme `localhost`, while
    /// `127.0.0.1:4317` is an error.
    pub fn parse(raw: &'a str) -> Option<Self> {
        if raw.bytes().any(|b| b < b' ' || b == 0x7f) {
            return None;
        }

        let (scheme, rest) = split_scheme(raw)?;
        let rest = rest.split('#').next().unwrap_or("");
        let rest = rest.split('?').next().unwrap_or("");

        let mut url = Self {
            raw,
            scheme: scheme.to_ascii_lowercase(),
            host: "",
            path: rest,
        };

        if !rest.starts_with('/') {
            if !scheme.is_empty() {
                // Opaque.
                url.path = "";
            } else if rest.split('/').next().unwrap_or("").contains(':') {
                return None;
            }
            return Some(url);
        }

        if let Some(authority) = rest.strip_prefix("//")
            && (!scheme.is_empty() || !authority.starts_with('/'))
        {
            let end = authority.find('/').unwrap_or(authority.len());
            let (user, host) = match authority[..end].rsplit_once('@') {
                Some((user, host)) => (user, host),
                None => ("", &authority[..end]),
            };
            if !valid_user(user) || !valid_host(&url.scheme, host) {
                return None;
            }
            url.host = host;
            url.path = &authority[end..];
        }

        valid_escapes(url.path).then_some(url)
    }

    /// Whether the scheme asks for a connection without TLS, or `None` if it
    /// does not decide (Go `grpcendpoint.Insecure`).
    pub fn insecure(&self) -> Option<bool> {
        match self.scheme.as_str() {
            "http" | "unix" | "unix-abstract" => Some(true),
            "https" => Some(false),
            _ => None,
        }
    }

    /// Go `grpcendpoint.Target`.
    pub fn grpc_target(&self) -> &'a str {
        match self.scheme.as_str() {
            "http" | "https" => self.host,
            "" if !self.host.is_empty() => self.host,
            _ => self.raw,
        }
    }
}

fn split_scheme(raw: &str) -> Option<(&str, &str)> {
    for (i, c) in raw.char_indices() {
        match c {
            'a'..='z' | 'A'..='Z' => {}
            '0'..='9' | '+' | '-' | '.' if i > 0 => {}
            ':' if i == 0 => return None,
            ':' => return Some((&raw[..i], &raw[i + 1..])),
            _ => break,
        }
    }
    Some(("", raw))
}

fn valid_escapes(s: &str) -> bool {
    escapes(s).all(|byte| byte.is_some())
}

/// The bytes that `%` introduces, `None` for a broken one.
fn escapes(s: &str) -> impl Iterator<Item = Option<u8>> {
    s.split('%').skip(1).map(|rest| {
        let hex = rest.get(..2)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u8::from_str_radix(hex, 16).ok()
    })
}

fn valid_user(user: &str) -> bool {
    user.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._:~!$&'()*+,;=%@".contains(&b))
        && valid_escapes(user)
}

fn is_host_byte(b: u8) -> bool {
    !b.is_ascii() || b.is_ascii_alphanumeric() || b"-_.~!$&'()*+,;=:[]<>\"".contains(&b)
}

/// Go `parseHost`: an escape may stand for a byte that is not ASCII, or for `%`.
fn valid_host(scheme: &str, host: &str) -> bool {
    let valid_part = |s: &str| {
        s.bytes().all(|b| b == b'%' || is_host_byte(b))
            && escapes(s).all(|byte| byte.is_some_and(|b| b >= 0x80 || b == b'%'))
    };

    let Some(start) = host.rfind('[') else {
        let colon = if matches!(scheme, "http" | "https") {
            host.find(':')
        } else {
            host.rfind(':')
        };
        return valid_port(colon.map_or("", |i| &host[i..])) && valid_part(host);
    };

    if start != 0 {
        return false;
    }
    let Some((address, port)) = host[1..].rsplit_once(']') else {
        return false;
    };
    let (address, zone) = match address.split_once("%25") {
        Some((address, zone)) => (address, Some(zone)),
        None => (address, None),
    };
    let valid_zone = |zone: &str| {
        !zone.is_empty()
            && zone.bytes().all(|b| b == b'%' || is_host_byte(b))
            && escapes(zone)
                .all(|byte| byte.is_some_and(|b| b == b'%' || b == b' ' || is_host_byte(b)))
    };
    valid_port(port) && address.parse::<Ipv6Addr>().is_ok() && zone.is_none_or(valid_zone)
}

fn valid_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit()))
}

/// Go `url.PathUnescape`. The result does not have to be UTF-8.
pub(crate) fn path_unescape(s: &str) -> Option<Vec<u8>> {
    valid_escapes(s).then(|| percent_encoding::percent_decode_str(s).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go `TestTarget`.
    #[test]
    fn grpc_target() {
        for (raw, want) in [
            ("http://example.com:4317/path", "example.com:4317"),
            ("HtTp://example.com:4317/path", "example.com:4317"),
            ("https://example.com:4317/path", "example.com:4317"),
            ("//example.com:4317/path", "example.com:4317"),
            ("//127.0.0.1:4317/prefix", "127.0.0.1:4317"),
            ("//[::1]:4317/prefix", "[::1]:4317"),
            ("unix:///tmp/otel.sock", "unix:///tmp/otel.sock"),
            ("unix-abstract:///otel.sock", "unix-abstract:///otel.sock"),
            ("custom:///service", "custom:///service"),
            ("dns://resolver/service:4317", "dns://resolver/service:4317"),
            ("//example.com:4317", "example.com:4317"),
            ("collector/path", "collector/path"),
            ("localhost:4317", "localhost:4317"),
            ("", ""),
        ] {
            assert_eq!(Url::parse(raw).unwrap().grpc_target(), want, "{raw}");
        }
    }

    /// Go `TestInsecure`.
    #[test]
    fn insecure() {
        for (raw, want) in [
            ("http://example.com", Some(true)),
            ("HtTpS://example.com", Some(false)),
            ("https://example.com", Some(false)),
            ("unix:///tmp/otel.sock", Some(true)),
            ("unix-abstract:///otel.sock", Some(true)),
            ("custom:///service", None),
            ("//example.com:4317", None),
        ] {
            assert_eq!(Url::parse(raw).unwrap().insecure(), want, "{raw}");
        }
    }

    #[test]
    fn parses_like_go() {
        for raw in [
            "127.0.0.1:4317",
            ":4317",
            "http://a:b/",
            "http://[::1/",
            "a\nb",
            "https://bad host/token",
            "https://a%20b/",
            "https://u ser@a/",
            "https://a/%zz",
            "http://a:1:2/",
            "http://[1.2.3.4]/",
            "http://a[::1]/",
            "https://é[::1]/",
            "https://é[/",
            "https://[é]/",
            "https://[::1]é/",
            "https://a/%é",
            "é://a/",
        ] {
            assert_eq!(Url::parse(raw), None, "{raw}");
        }

        for raw in [
            "x://a:b:1/",
            "http://[::1]:1/",
            "http://[fe80::1%25en0]/",
            "http://%D0%B0/",
            "http://a<b/",
            "https://é/",
            "https://é]/é",
        ] {
            assert!(Url::parse(raw).is_some(), "{raw}");
        }

        let url = Url::parse("https://user:pw@host:1/a%2Fb/?q#f").unwrap();
        assert_eq!((url.host, url.path), ("host:1", "/a%2Fb/"));

        assert_eq!(path_unescape("a%20b+c").unwrap(), b"a b+c");
        assert_eq!(path_unescape("%FF").unwrap(), b"\xff");
        assert_eq!(path_unescape("a%2"), None);
    }
}
