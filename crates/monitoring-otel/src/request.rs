//! Go `semconv/v1.20.0/httpconv`: the attributes of the server side of a
//! request.

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use http::header::{AUTHORIZATION, HOST, USER_AGENT};
use http::{HeaderName, Request, Version};
use opentelemetry::KeyValue;
use opentelemetry::trace::Status;

const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

pub(crate) fn attributes(req: &Request<()>, remote_addr: &str) -> Vec<KeyValue> {
    let header = |name: HeaderName| {
        req.headers()
            .get(name)
            .map_or_else(Default::default, |v| String::from_utf8_lossy(v.as_bytes()))
    };
    let string = |key: &'static str, value: &str| KeyValue::new(key, value.to_owned());

    let host = match req.uri().authority() {
        Some(authority) => authority.as_str().into(),
        None => header(HOST),
    };
    let host = if host.is_empty() { "imgproxy" } else { &host };
    let (host, port) = split_host_port(host);

    let mut attrs = vec![
        string("http.method", req.method().as_str()),
        string("http.scheme", "http"),
        string(
            "net.protocol.version",
            match req.version() {
                Version::HTTP_10 => "1.0",
                Version::HTTP_2 => "2.0",
                _ => "1.1",
            },
        ),
        string("net.host.name", host),
    ];
    if let Some(port) = port.filter(|port| *port != 80 && *port != 0) {
        attrs.push(KeyValue::new("net.host.port", i64::from(port)));
    }

    let (peer, peer_port) = split_host_port(remote_addr);
    if !peer.is_empty() {
        attrs.push(string("net.sock.peer.addr", peer));
        if let Some(port) = peer_port.filter(|port| *port != 0) {
            attrs.push(KeyValue::new("net.sock.peer.port", i64::from(port)));
        }
    }

    let user_agent = header(USER_AGENT);
    if !user_agent.is_empty() {
        attrs.push(string("user_agent.original", &user_agent));
    }
    if let Some(user) = basic_auth_user(&header(AUTHORIZATION)) {
        attrs.push(KeyValue::new("enduser.id", user));
    }
    let forwarded_for = header(FORWARDED_FOR);
    let client_ip = forwarded_for.split(',').next().unwrap_or("");
    if !client_ip.is_empty() {
        attrs.push(string("http.client_ip", client_ip));
    }

    attrs
}

fn split_host_port(s: &str) -> (&str, Option<u16>) {
    if let Some(rest) = s.strip_prefix('[') {
        let Some((host, rest)) = rest.rsplit_once(']') else {
            return ("", None);
        };
        return match rest.strip_prefix(':') {
            Some(port) => (host, port.parse().ok()),
            // Go does not take "[::1]x:1" apart.
            None if rest.contains(':') => ("", None),
            None => (host, None),
        };
    }

    match s.split_once(':') {
        None => (s, None),
        // An IPv6 address without brackets.
        Some((_, port)) if port.contains(':') => ("", None),
        Some((host, port)) => (host, port.parse().ok()),
    }
}

/// Go `Request.BasicAuth` without the password.
fn basic_auth_user(authorization: &str) -> Option<String> {
    let (scheme, credentials) = authorization.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let credentials = BASE64_STANDARD.decode(credentials).ok()?;
    let user = credentials.split(|b| *b == b':').next()?;
    (user.len() < credentials.len()).then(|| String::from_utf8_lossy(user).into_owned())
}

/// Go `httpconv.ServerStatus`: only the codes of the server are errors.
pub(crate) fn status(code: u16) -> Status {
    match code {
        100..=103 | 200..=208 | 226 | 300..=305 | 307 | 308 => Status::Unset,
        400..=417 | 421..=426 | 428 | 429 | 431 | 451 => Status::Unset,
        500..=508 | 510 | 511 => Status::error(""),
        _ => Status::error(format!("Invalid HTTP status code {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_hosts() {
        for (s, want) in [
            ("", ("", None)),
            ("host", ("host", None)),
            ("host:81", ("host", Some(81))),
            ("host:x", ("host", None)),
            ("[::1]", ("::1", None)),
            ("[::1]:81", ("::1", Some(81))),
            ("::1", ("", None)),
        ] {
            assert_eq!(split_host_port(s), want, "{s}");
        }
    }
}
