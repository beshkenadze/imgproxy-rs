//! What the Go SDKs read from `http.Request`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use http::Request;
use http::header::HOST;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

/// Go `Request.Host`: the authority of the URL, otherwise the `Host` header.
pub fn host(req: &Request<()>) -> Cow<'_, str> {
    match req.uri().authority() {
        Some(authority) => authority.as_str().into(),
        None => req
            .headers()
            .get(HOST)
            .map_or_else(Cow::default, |v| String::from_utf8_lossy(v.as_bytes())),
    }
}

/// Go `Request.RemoteAddr`, which the server puts into the extensions of the
/// request: `ip:port`, or `@` for a Unix socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteAddr(pub Arc<str>);

pub fn remote_addr(req: &Request<()>) -> Option<&str> {
    req.extensions().get::<RemoteAddr>().map(|addr| &*addr.0)
}

/// The headers as in Go: canonical names, all values of a name together, and no
/// `Host`, which Go keeps apart.
pub fn headers(req: &Request<()>) -> BTreeMap<String, Vec<String>> {
    let mut headers = BTreeMap::<String, Vec<String>>::new();

    for (name, value) in req.headers() {
        if name != HOST {
            headers
                .entry(canonical_header_name(name.as_str()))
                .or_default()
                .push(String::from_utf8_lossy(value.as_bytes()).into_owned());
        }
    }
    headers
}

/// Go `http.CanonicalHeaderKey`.
pub fn canonical_header_name(name: &str) -> String {
    let mut upper = true;
    name.chars()
        .map(|c| {
            let c = if upper {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            };
            upper = c == '-';
            c
        })
        .collect()
}

/// Go `URL.Path`.
pub fn decoded_path(req: &Request<()>) -> Cow<'_, str> {
    percent_decode_str(req.uri().path()).decode_utf8_lossy()
}

/// Go escapes everything else in a path.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b',')
    .remove(b'/')
    .remove(b':')
    .remove(b';')
    .remove(b'=')
    .remove(b'@');

/// Go `URL.EscapedPath` of a decoded path.
pub fn escape_path(path: &str) -> String {
    utf8_percent_encode(path, PATH).to_string()
}

/// Go escapes everything else in a query, and a space becomes `+`.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Go `url.ParseQuery`: the valid pairs, and whether all of them are valid.
pub fn parse_query(query: &str) -> (BTreeMap<String, Vec<String>>, bool) {
    let mut values = BTreeMap::<String, Vec<String>>::new();
    let mut valid = true;

    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));

        match (unescape_query(key), unescape_query(value)) {
            (Some(key), Some(value)) if !pair.contains(';') => {
                values.entry(key).or_default().push(value);
            }
            _ => valid = false,
        }
    }
    (values, valid)
}

fn unescape_query(s: &str) -> Option<String> {
    let valid = s.split('%').skip(1).all(|rest| {
        let rest = rest.as_bytes();
        rest.len() >= 2 && rest[..2].iter().all(u8::is_ascii_hexdigit)
    });

    valid.then(|| {
        percent_decode_str(&s.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned()
    })
}

/// Go `Values.Encode`: sorted by key.
pub fn encode_query(values: &BTreeMap<String, Vec<String>>) -> String {
    let escape = |s: &str| {
        utf8_percent_encode(s, QUERY)
            .to_string()
            .replace("%20", "+")
    };

    values
        .iter()
        .flat_map(|(key, values)| values.iter().map(move |value| (key, value)))
        .map(|(key, value)| format!("{}={}", escape(key), escape(value)))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_origin_form_request() {
        let mut req = Request::get("/a%20b?x=1")
            .header("host", "example.com:8080")
            .header("x-request-id", "1")
            .header("accept", "a")
            .header("accept", "b")
            .body(())
            .unwrap();

        assert_eq!(host(&req), "example.com:8080");
        assert_eq!(decoded_path(&req), "/a b");
        assert_eq!(
            headers(&req),
            BTreeMap::from([
                ("Accept".to_owned(), vec!["a".to_owned(), "b".to_owned()]),
                ("X-Request-Id".to_owned(), vec!["1".to_owned()]),
            ])
        );

        assert_eq!(remote_addr(&req), None);
        req.extensions_mut().insert(RemoteAddr("[::1]:80".into()));
        assert_eq!(remote_addr(&req).unwrap(), "[::1]:80");
    }

    #[test]
    fn escapes_like_go() {
        assert_eq!(
            escape_path("/a b:c@d/é!(%)?"),
            "/a%20b:c@d/%C3%A9%21%28%25%29%3F"
        );

        let (values, valid) = parse_query("b=2&a=x+y%26&a=*&c");
        assert!(valid);
        assert_eq!(encode_query(&values), "a=x+y%26&a=%2A&b=2&c=");

        let (values, valid) = parse_query("a=%zz&b=1;c=2&d=3");
        assert!(!valid);
        assert_eq!(encode_query(&values), "d=3");
    }
}
