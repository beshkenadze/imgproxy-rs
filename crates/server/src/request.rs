use std::sync::Arc;

use http::{HeaderMap, Method};
use imgproxy_errorreport::RemoteAddr;
use percent_encoding::percent_decode_str;

use crate::Context;

/// What a handler gets as Go `*http.Request`. No handler reads the request
/// body, so it is not here.
#[derive(Clone, Debug)]
pub struct Request {
    head: Arc<http::Request<()>>,
    /// The request target as the client sent it (Go `RequestURI`).
    pub request_uri: String,
    /// The decoded path (Go `URL.Path`).
    pub path: String,
    /// The path of the matched route with the path prefix and without the
    /// final `*`, set by the router. Handlers cut it from `request_uri`.
    pub pattern: String,
    /// The address of the client, taken from the proxy headers if there are any.
    pub remote_addr: Arc<str>,
    ctx: Context,
}

impl Request {
    /// `None` if the path has an invalid percent-encoding.
    pub fn new(
        head: http::Request<()>,
        remote_addr: impl Into<Arc<str>>,
        ctx: Context,
    ) -> Option<Self> {
        if !valid_escapes(head.uri().path()) {
            return None;
        }

        Some(Self {
            request_uri: head.uri().to_string(),
            path: percent_decode_str(head.uri().path())
                .decode_utf8_lossy()
                .into_owned(),
            pattern: String::new(),
            remote_addr: remote_addr.into(),
            ctx,
            head: Arc::new(head),
        })
    }

    /// The request as the other crates take it.
    pub fn head(&self) -> &Arc<http::Request<()>> {
        &self.head
    }

    /// Puts the address into the head, where the error reporters look for it.
    pub(crate) fn share_remote_addr(&mut self) {
        let addr = RemoteAddr(Arc::clone(&self.remote_addr));
        Arc::make_mut(&mut self.head).extensions_mut().insert(addr);
    }

    pub fn method(&self) -> &Method {
        self.head.method()
    }

    pub fn headers(&self) -> &HeaderMap {
        self.head.headers()
    }

    /// The value of a header, empty if it is not set (Go `Header.Get`).
    pub fn header(&self, name: &str) -> &str {
        self.headers()
            .get(name)
            .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
            .unwrap_or_default()
    }

    pub fn context(&self) -> &Context {
        &self.ctx
    }

    pub fn set_context(&mut self, ctx: Context) {
        self.ctx = ctx;
    }

    /// The host part of `remote_addr`, empty if it has no port.
    pub(crate) fn client_ip(&self) -> &str {
        split_host_port(&self.remote_addr).map_or("", |(host, _)| host)
    }
}

fn valid_escapes(s: &str) -> bool {
    s.split('%')
        .skip(1)
        .all(|part| part.len() >= 2 && part.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit))
}

/// Go `net.SplitHostPort`. The error is the reason without the address.
pub fn split_host_port(addr: &str) -> Result<(&str, &str), &'static str> {
    const MISSING_PORT: &str = "missing port in address";
    const TOO_MANY_COLONS: &str = "too many colons in address";

    let (rest, port) = addr.rsplit_once(':').ok_or(MISSING_PORT)?;

    let (host, tail) = match addr.strip_prefix('[') {
        Some(inner) => {
            let (host, tail) = inner.split_once(']').ok_or("missing ']' in address")?;
            if tail.is_empty() {
                return Err(MISSING_PORT);
            }
            if tail.len() != port.len() + 1 {
                return Err(if tail.starts_with(':') {
                    TOO_MANY_COLONS
                } else {
                    MISSING_PORT
                });
            }
            (host, tail)
        }
        None if rest.contains(':') => return Err(TOO_MANY_COLONS),
        None => (rest, port),
    };

    if host.contains('[') || tail.contains('[') {
        return Err("unexpected '[' in address");
    }
    if (addr.starts_with('[') && tail.contains(']'))
        || (!addr.starts_with('[') && addr.contains(']'))
    {
        return Err("unexpected ']' in address");
    }

    Ok((host, port))
}

/// Go `net.JoinHostPort`.
pub(crate) fn join_host_port(host: &str, port: &str) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_host_and_port() {
        for (addr, expected) in [
            ("127.0.0.1:80", Ok(("127.0.0.1", "80"))),
            (":8080", Ok(("", "8080"))),
            ("[::1]:80", Ok(("::1", "80"))),
            ("original:8080", Ok(("original", "8080"))),
            ("-1.-1.-1.-1", Err("missing port in address")),
            ("::1:80", Err("too many colons in address")),
            ("[::1]", Err("missing port in address")),
            ("[::1", Err("missing ']' in address")),
        ] {
            assert_eq!(split_host_port(addr), expected, "{addr}");
        }
    }

    #[test]
    fn decodes_the_path() {
        let new = |uri: &str| {
            let head = http::Request::get(uri).body(()).unwrap();
            Request::new(head, String::new(), Context::background())
        };

        let req = new("/a%2Fb/plain/http://x/%D1%8F.jpg?q=%zz").unwrap();
        assert_eq!(req.path, "/a/b/plain/http://x/я.jpg");
        assert_eq!(req.request_uri, "/a%2Fb/plain/http://x/%D1%8F.jpg?q=%zz");

        assert!(new("/100%").is_none());
        assert!(new("/%zz").is_none());
        assert!(new("/%4").is_none());
    }
}
