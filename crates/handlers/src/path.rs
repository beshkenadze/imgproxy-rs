use std::sync::LazyLock;

use imgproxy_base::errctx::Result;
use imgproxy_fetcher_transport::SCHEME_LOCAL;
use imgproxy_server::Request;
use regex::Regex;

use crate::new_invalid_path_error;

/// Finds a scheme with a single slash. The first class is Go's `\S`, which
/// knows only ASCII spaces.
static FIX_PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([^\t\n\f\r ]+):/([^/])").expect("valid regex"));

/// Splits the request URI into the path and the signature, in this order.
pub fn split_path_signature(req: &Request) -> Result<(String, String)> {
    let uri = req.request_uri.as_str();
    let uri = uri.split_once('?').map_or(uri, |(uri, _)| uri);

    // The pattern has the global prefix and the prefix of the route.
    let uri = uri.strip_prefix(&req.pattern).unwrap_or(uri);
    let uri = uri.strip_prefix('/').unwrap_or(uri);

    let (signature, path) = uri.split_once('/').unwrap_or((uri, ""));
    if signature.is_empty() || path.is_empty() {
        return Err(new_invalid_path_error(path));
    }

    let path = redenormalize_path(path);
    if path.is_empty() {
        return Err(new_invalid_path_error(&path));
    }

    Ok((path, signature.to_owned()))
}

/// Undoes the path normalization of some browsers and reverse proxies, and
/// trims the leading slash.
pub fn redenormalize_path(path: &str) -> String {
    let (options, plain_url) = match path.strip_prefix("plain/") {
        Some(plain_url) => ("", Some(plain_url)),
        None => match path.split_once("/plain/") {
            Some((options, plain_url)) => (options, Some(plain_url)),
            None => (path, None),
        },
    };

    // Some proxies encode `:` in the options.
    let mut path = options.replace("%3A", ":");

    if let Some(plain_url) = plain_url {
        path.push_str("/plain/");

        // Some proxies replace `scheme://` with `scheme:/`.
        match FIX_PATH_RE.captures(plain_url) {
            Some(captures) => {
                let scheme = &captures[1];
                let slashes = if scheme == SCHEME_LOCAL { "///" } else { "//" };
                path.push_str(scheme);
                path.push(':');
                path.push_str(slashes);
                path.push_str(&plain_url[scheme.len() + ":/".len()..]);
            }
            None => path.push_str(plain_url),
        }
    }

    match path.strip_prefix('/') {
        Some(path) => path.to_owned(),
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use imgproxy_server::Context;

    use super::*;
    use crate::InvalidUrlError;

    fn split(prefix: &str, uri: &str) -> Result<(String, String)> {
        let head = http::Request::get(uri).body(()).unwrap();
        let mut req = Request::new(head, String::new(), Context::background()).unwrap();
        req.pattern = prefix.to_owned();
        split_path_signature(&req)
    }

    #[test]
    fn parse_path() {
        const PLAIN: &str = "rs:fill:300:200/plain/http://example.com/image.jpg";
        const PLAIN_HTTPS: &str = "rs:fill:300:200/plain/https://example.com/path/to/image.jpg";

        for (name, prefix, uri, expected) in [
            (
                "BasicPath",
                "",
                "/dummy_signature/rs:fill:300:200/plain/http://example.com/image.jpg",
                PLAIN,
            ),
            (
                "PathWithQueryParams",
                "",
                "/dummy_signature/rs:fill:300:200/plain/http://example.com/image.jpg?param1=value1&param2=value2",
                PLAIN,
            ),
            (
                "PathWithPrefix",
                "/imgproxy",
                "/imgproxy/dummy_signature/rs:fill:300:200/plain/http://example.com/image.jpg",
                PLAIN,
            ),
            (
                "PathWithPlainUrlRedenormalization",
                "",
                "/dummy_signature/rs:fill:300:200/plain/https:/example.com/path/to/image.jpg",
                PLAIN_HTTPS,
            ),
            (
                "PathWithOptionsSeparatorUnescapingPLain",
                "",
                "/dummy_signature/rs%3Afill%3A300%3A200/plain/https://example.com/path/to/image.jpg",
                PLAIN_HTTPS,
            ),
            (
                "PathWithOptionsSeparatorUnescapingBas64",
                "",
                "/dummy_signature/rs%3Afill%3A300%3A200/abc/abc",
                "rs:fill:300:200/abc/abc",
            ),
        ] {
            let (path, signature) = split(prefix, uri).unwrap();
            assert_eq!(path, expected, "{name}");
            assert_eq!(signature, "dummy_signature", "{name}");
        }
    }

    #[test]
    fn parse_invalid_path() {
        for (name, uri) in [
            ("NoSignatureSeparator", "/invalid_path_without_slash"),
            ("EmptyPath", "/"),
            ("OnlySignature", "/signature_only"),
            ("EmptyPathAfterRedenormalization", "/dummy_signature//"),
        ] {
            let err = split("", uri).unwrap_err();
            assert!(err.is::<InvalidUrlError>(), "{name}");
            assert_eq!(err.status_code(), 404, "{name}");
        }
    }

    #[test]
    fn redenormalize_path_http_protocol() {
        for (name, input, expected) in [
            (
                "HTTP",
                "plain/http:/example.com/image.jpg",
                "plain/http://example.com/image.jpg",
            ),
            (
                "HTTPS",
                "plain/https:/example.com/image.jpg",
                "plain/https://example.com/image.jpg",
            ),
            (
                "Local",
                "plain/local:/image.jpg",
                "plain/local:///image.jpg",
            ),
            (
                "WithOptions",
                "/rs:fill:300:200/plain/http:/example.com/image.jpg",
                "rs:fill:300:200/plain/http://example.com/image.jpg",
            ),
            (
                "NormalizedPath",
                "/plain/http://example.com/image.jpg",
                "plain/http://example.com/image.jpg",
            ),
            (
                "ProtocolMissing",
                "/rs:fill:300:200/plain/example.com/image.jpg",
                "rs:fill:300:200/plain/example.com/image.jpg",
            ),
            ("EmptyString", "", ""),
            ("SingleSlash", "/", ""),
            (
                "NoPlainPrefix",
                "/http:/example.com/image.jpg",
                "http:/example.com/image.jpg",
            ),
            (
                "NoProtocol",
                "/plain/example.com/image.jpg",
                "plain/example.com/image.jpg",
            ),
            ("EndsWithProtocol", "/plain/http:", "plain/http:"),
            ("OnlyProtocol", "/plain/http:/test", "plain/http://test"),
            // Not in Go: the last `:/` of the URL is the one that gets fixed.
            (
                "GreedyMatch",
                "plain/http:/a.com/x:/b",
                "plain/http:/a.com/x://b",
            ),
        ] {
            assert_eq!(redenormalize_path(input), expected, "{name}");
        }
    }
}
