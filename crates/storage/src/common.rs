//! Port of the Go `storage/common` package.

use http::HeaderMap;
use imgproxy_httpheaders as httpheaders;

/// An empty list of allowed buckets allows all of them.
pub fn is_bucket_allowed(bucket: &str, allowed: &[String], denied: &[String]) -> bool {
    let contains = |list: &[String]| list.iter().any(|b| b == bucket);

    (allowed.is_empty() || contains(allowed)) && !contains(denied)
}

/// Reports whether the object was not modified according to the request and
/// the response headers. `ETag` has a higher priority than `Last-Modified`.
pub fn is_not_modified(req_header: &HeaderMap, resp_header: &HeaderMap) -> bool {
    let (have, matches) = httpheaders::compare_etag(req_header, resp_header);
    if have {
        return matches;
    }

    let (have, matches) = httpheaders::compare_last_modified(req_header, resp_header);
    have && matches
}

// The Go package has no tests.
#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;
    use http::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};

    #[test]
    fn bucket_lists() {
        let list = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();

        for (allowed, denied, expected) in [
            ("", "", true),
            ("a b", "", true),
            ("b", "", false),
            ("", "a", false),
            ("a", "a", false),
            ("", "b", true),
        ] {
            assert_eq!(
                is_bucket_allowed("a", &list(allowed), &list(denied)),
                expected,
                "{allowed:?} {denied:?}"
            );
        }
    }

    #[test]
    fn etag_wins_over_last_modified() {
        const DATE: HeaderValue = HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT");

        let mut req = HeaderMap::new();
        let mut resp = HeaderMap::new();
        assert!(!is_not_modified(&req, &resp));

        req.insert(IF_MODIFIED_SINCE, DATE);
        resp.insert(LAST_MODIFIED, DATE);
        assert!(is_not_modified(&req, &resp));

        req.insert(IF_NONE_MATCH, HeaderValue::from_static("\"a\""));
        resp.insert(ETAG, HeaderValue::from_static("\"b\""));
        assert!(!is_not_modified(&req, &resp));
    }
}
