use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Request, Uri};

/// Replaces the values of `key` in `to` with the ones from `from`, if any.
fn copy_key(from: &HeaderMap, to: &mut HeaderMap, key: &HeaderName) {
    let mut values = from.get_all(key).iter();

    if let Some(first) = values.next() {
        to.insert(key, first.clone());
        for value in values {
            to.append(key, value.clone());
        }
    }
}

fn parse_names(names: &[impl AsRef<str>]) -> impl Iterator<Item = HeaderName> {
    names.iter().filter_map(|name| name.as_ref().parse().ok())
}

/// Copies the headers named in `only`, replacing the existing values.
pub fn copy(from: &HeaderMap, to: &mut HeaderMap, only: &[impl AsRef<str>]) {
    for key in parse_names(only) {
        copy_key(from, to, &key);
    }
}

/// Copies all headers. Without `overwrite`, headers that `to` already has stay
/// as they are.
pub fn copy_all(from: &HeaderMap, to: &mut HeaderMap, overwrite: bool) {
    for key in from.keys() {
        if overwrite || !to.contains_key(key) {
            copy_key(from, to, key);
        }
    }
}

/// Copies the headers named in `only` from the request. `Host` is the host
/// that the request is addressed to, see [`request_host`].
pub fn copy_from_request<B>(req: &Request<B>, header: &mut HeaderMap, only: &[impl AsRef<str>]) {
    for key in parse_names(only) {
        if key == header::HOST {
            header.insert(key, request_host(req));
        } else {
            copy_key(req.headers(), header, &key);
        }
    }
}

/// Copies all headers to the request, replacing the existing values.
///
/// Go keeps the host in `Request.Host`, here it is the `Host` header. An empty
/// host unsets it, so that the client takes the host from the URL, as in Go.
pub fn copy_to_request<B>(header: &HeaderMap, req: &mut Request<B>) {
    for key in header.keys() {
        if key != header::HOST {
            copy_key(header, req.headers_mut(), key);
        }
    }

    match header.get(header::HOST) {
        Some(host) if host.is_empty() => {
            req.headers_mut().remove(header::HOST);
        }
        Some(host) => {
            req.headers_mut().insert(header::HOST, host.clone());
        }
        None => {}
    }
}

/// Go `Request.Host` of a server request: the host of an absolute request URI
/// (always the case in HTTP/2), otherwise the `Host` header.
fn request_host<B>(req: &Request<B>) -> HeaderValue {
    uri_host(req.uri())
        .or_else(|| req.headers().get(header::HOST).cloned())
        .unwrap_or(HeaderValue::from_static(""))
}

fn uri_host(uri: &Uri) -> Option<HeaderValue> {
    let authority = uri.authority()?.as_str();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    HeaderValue::from_str(host).ok()
}

// `HeaderMap` cannot hold a name without values, so the `nil` entries of the Go
// tests are left out.
#[cfg(test)]
mod tests {
    use super::*;

    fn headers(items: &[(&str, &str)]) -> HeaderMap {
        items
            .iter()
            .map(|(k, v)| {
                (
                    k.parse::<HeaderName>().unwrap(),
                    v.parse::<HeaderValue>().unwrap(),
                )
            })
            .collect()
    }

    fn values<'a>(header: &'a HeaderMap, name: &str) -> Vec<&'a str> {
        header
            .get_all(name)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect()
    }

    #[test]
    fn copy_only_named() {
        let from = headers(&[
            ("X-Test-1", "value1"),
            ("X-Test-1", "value2"),
            ("X-Test-2", "value3"),
            ("X-Test-3", "value4"),
        ]);
        let mut to = headers(&[
            ("X-Test-1", "oldvalue"),
            ("X-Test-4", "value5"),
            ("X-Test-5", "value6"),
        ]);

        copy(
            &from,
            &mut to,
            &[
                "X-Test-1",
                "x-test-3",
                "X-Test-4",
                "X-Non-Existent",
                "bad name",
            ],
        );

        assert_eq!(values(&to, "X-Test-1"), ["value1", "value2"]);
        assert_eq!(values(&to, "X-Test-3"), ["value4"]);
        assert_eq!(values(&to, "X-Test-4"), ["value5"]);
        assert_eq!(values(&to, "X-Test-5"), ["value6"]);
        assert!(!to.contains_key("X-Test-2"));
    }

    #[test]
    fn copy_all_headers() {
        let from = headers(&[
            ("X-Test-1", "value1"),
            ("X-Test-1", "value2"),
            ("X-Test-2", "value3"),
        ]);
        let to = headers(&[
            ("X-Test-1", "oldvalue"),
            ("X-Test-3", "value4"),
            ("X-Test-4", "value5"),
        ]);

        let mut kept = to.clone();
        copy_all(&from, &mut kept, false);
        assert_eq!(
            kept,
            headers(&[
                ("X-Test-1", "oldvalue"),
                ("X-Test-2", "value3"),
                ("X-Test-3", "value4"),
                ("X-Test-4", "value5"),
            ])
        );

        let mut overwritten = to;
        copy_all(&from, &mut overwritten, true);
        assert_eq!(
            overwritten,
            headers(&[
                ("X-Test-1", "value1"),
                ("X-Test-1", "value2"),
                ("X-Test-2", "value3"),
                ("X-Test-3", "value4"),
                ("X-Test-4", "value5"),
            ])
        );
    }

    #[test]
    fn copy_headers_from_request() {
        let mut req = Request::get("http://example.com").body(()).unwrap();
        *req.headers_mut() = headers(&[
            ("X-Test-1", "value1"),
            ("X-Test-1", "value2"),
            ("X-Test-2", "value3"),
        ]);
        let mut header = headers(&[
            ("X-Test-1", "oldvalue"),
            ("X-Test-3", "value4"),
            ("X-Test-4", "value5"),
        ]);

        copy_from_request(
            &req,
            &mut header,
            &["X-Test-1", "x-test-2", "host", "X-Non-Existent"],
        );

        assert_eq!(values(&header, "X-Test-1"), ["value1", "value2"]);
        assert_eq!(values(&header, "X-Test-2"), ["value3"]);
        assert_eq!(values(&header, "X-Test-3"), ["value4"]);
        assert_eq!(values(&header, "X-Test-4"), ["value5"]);
        assert_eq!(values(&header, "Host"), ["example.com"]);
    }

    #[test]
    fn request_host_sources() {
        for (uri, host_header, expected) in [
            ("/path", "header.com:8080", "header.com:8080"),
            ("/path", "", ""),
            ("http://uri.com:81/path", "header.com", "uri.com:81"),
            ("http://user:pw@uri.com/", "header.com", "uri.com"),
        ] {
            let req = Request::get(uri)
                .header(header::HOST, host_header)
                .body(())
                .unwrap();
            assert_eq!(request_host(&req), expected, "{uri}");
        }

        assert_eq!(request_host(&Request::new(())), "");
    }

    #[test]
    fn copy_headers_to_request() {
        let mut req = Request::get("http://example.com").body(()).unwrap();
        *req.headers_mut() = headers(&[
            ("X-Test-1", "oldvalue"),
            ("X-Test-3", "value4"),
            ("X-Test-4", "value5"),
        ]);
        let header = headers(&[
            ("X-Test-1", "value1"),
            ("X-Test-1", "value2"),
            ("X-Test-2", "value3"),
            ("Host", "newhost.com"),
        ]);

        copy_to_request(&header, &mut req);

        assert_eq!(values(req.headers(), "X-Test-1"), ["value1", "value2"]);
        assert_eq!(values(req.headers(), "X-Test-2"), ["value3"]);
        assert_eq!(values(req.headers(), "X-Test-3"), ["value4"]);
        assert_eq!(values(req.headers(), "X-Test-4"), ["value5"]);
        assert_eq!(values(req.headers(), "Host"), ["newhost.com"]);

        copy_to_request(&headers(&[("Host", "")]), &mut req);
        assert!(!req.headers().contains_key("Host"));
    }
}
