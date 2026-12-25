use http::{HeaderMap, HeaderValue};

use crate::http_time::parse_http_time;
use crate::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};

/// Go `Header.Get`: empty if the header is not set.
fn header_bytes<'a>(header: &'a HeaderMap, name: &str) -> &'a [u8] {
    header.get(name).map_or(b"", HeaderValue::as_bytes)
}

/// Compares the `ETag` response header with the `If-None-Match` request header.
///
/// The first result tells that both headers are present. The second one tells
/// that they match, so the resource has not been modified.
pub fn compare_etag(req_header: &HeaderMap, resp_header: &HeaderMap) -> (bool, bool) {
    compare_etag_value(header_bytes(req_header, IF_NONE_MATCH), resp_header)
}

/// [`compare_etag`] with the raw `If-None-Match` value.
pub fn compare_etag_value(if_none_match: &[u8], resp_header: &HeaderMap) -> (bool, bool) {
    let etag = header_bytes(resp_header, ETAG);
    if if_none_match.is_empty() || etag.is_empty() {
        return (false, false);
    }

    (true, unquote_etag(etag) == unquote_etag(if_none_match))
}

/// Removes the weak prefix `W/` and the quotes from the ETag value.
pub fn unquote_etag(etag: &[u8]) -> &[u8] {
    let mut etag = etag.strip_prefix(b"W/").unwrap_or(etag);
    while let [b'"', rest @ ..] | [rest @ .., b'"'] = etag {
        etag = rest;
    }
    etag
}

/// Compares the `Last-Modified` response header with the `If-Modified-Since`
/// request header.
///
/// The first result tells that both headers are present and valid. The second
/// one tells that the resource has not been modified since the requested time.
pub fn compare_last_modified(req_header: &HeaderMap, resp_header: &HeaderMap) -> (bool, bool) {
    compare_last_modified_value(header_bytes(req_header, IF_MODIFIED_SINCE), resp_header)
}

/// [`compare_last_modified`] with the raw `If-Modified-Since` value.
pub fn compare_last_modified_value(
    if_modified_since: &[u8],
    resp_header: &HeaderMap,
) -> (bool, bool) {
    let parsed = (
        parse_http_time(if_modified_since),
        parse_http_time(header_bytes(resp_header, LAST_MODIFIED)),
    );

    match parsed {
        (Some(if_modified_since), Some(last_modified)) => {
            (true, last_modified <= if_modified_since)
        }
        _ => (false, false),
    }
}

// The Go package has no tests for these functions.
#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &'static str, value: &'static str) -> HeaderMap {
        HeaderMap::from_iter([(name.parse().unwrap(), HeaderValue::from_static(value))])
    }

    #[test]
    fn etag() {
        for (if_none_match, etag, expected) in [
            ("\"abc\"", "\"abc\"", (true, true)),
            ("W/\"abc\"", "\"abc\"", (true, true)),
            ("abc", "W/\"abc\"", (true, true)),
            ("\"abc\"", "\"def\"", (true, false)),
            ("", "\"abc\"", (false, false)),
            ("\"abc\"", "", (false, false)),
        ] {
            assert_eq!(
                compare_etag(&header(IF_NONE_MATCH, if_none_match), &header(ETAG, etag)),
                expected,
                "{if_none_match} {etag}"
            );
        }

        assert_eq!(
            compare_etag(&HeaderMap::new(), &HeaderMap::new()),
            (false, false)
        );
    }

    #[test]
    fn last_modified() {
        const EARLY: &str = "Mon, 02 Jan 2023 15:04:05 GMT";
        const LATE: &str = "Tue, 03 Jan 2023 15:04:05 GMT";

        for (if_modified_since, last_modified, expected) in [
            (EARLY, EARLY, (true, true)),
            (LATE, EARLY, (true, true)),
            (EARLY, LATE, (true, false)),
            ("Tuesday, 03-Jan-23 15:04:05 GMT", EARLY, (true, true)),
            ("Tue Jan  3 15:04:05 2023", EARLY, (true, true)),
            ("", EARLY, (false, false)),
            (EARLY, "", (false, false)),
            ("yesterday", EARLY, (false, false)),
            (EARLY, "yesterday", (false, false)),
        ] {
            assert_eq!(
                compare_last_modified(
                    &header(IF_MODIFIED_SINCE, if_modified_since),
                    &header(LAST_MODIFIED, last_modified)
                ),
                expected,
                "{if_modified_since} / {last_modified}"
            );
        }
    }

    /// Go compares the bytes, whatever they are.
    #[test]
    fn etag_non_utf8() {
        let bytes = |name: &str, value: &[u8]| {
            HeaderMap::from_iter([(
                name.parse().unwrap(),
                HeaderValue::from_bytes(value).unwrap(),
            )])
        };

        for (if_none_match, etag, expected) in [
            (&b"\"a\xff\""[..], &b"\"b\xff\""[..], (true, false)),
            (b"\"a\xff\"", b"W/\"a\xff\"", (true, true)),
            (b"\"a\xfe\"", b"\"a\xff\"", (true, false)),
            (b"\xff", b"\"abc\"", (true, false)),
        ] {
            assert_eq!(
                compare_etag(&bytes(IF_NONE_MATCH, if_none_match), &bytes(ETAG, etag)),
                expected,
                "{if_none_match:?} {etag:?}"
            );
        }
    }

    /// `http.ParseTime` accepts dates before 1970 and a wrong weekday.
    #[test]
    fn last_modified_lenient_dates() {
        const BEFORE_EPOCH: &str = "Wed, 31 Dec 1969 23:59:59 GMT";
        const WRONG_WEEKDAY: &str = "Tue, 02 Jan 2023 15:04:05 GMT";

        for (if_modified_since, last_modified, expected) in [
            (WRONG_WEEKDAY, BEFORE_EPOCH, (true, true)),
            (BEFORE_EPOCH, WRONG_WEEKDAY, (true, false)),
        ] {
            assert_eq!(
                compare_last_modified(
                    &header(IF_MODIFIED_SINCE, if_modified_since),
                    &header(LAST_MODIFIED, last_modified)
                ),
                expected,
                "{if_modified_since} / {last_modified}"
            );
        }
    }
}
