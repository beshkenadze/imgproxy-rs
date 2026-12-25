//! Port of the Go `httprange` package.

use std::fmt;

use http::{Response, StatusCode, Version};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidRangeError;

impl fmt::Display for InvalidRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid range")
    }
}

impl std::error::Error for InvalidRangeError {}

/// Parses a `Range` header value into the start and end positions, both
/// inclusive. Only the first range counts.
///
/// The result is `(0, 0)` if the header is not present (an empty string), and
/// the end is -1 if the range has no end. A range without a start is invalid.
pub fn parse(s: &str) -> Result<(i64, i64), InvalidRangeError> {
    if s.is_empty() {
        return Ok((0, 0));
    }

    let (start, end) = s
        .strip_prefix("bytes=")
        .and_then(|ranges| ranges.split(',').map(trim).find(|range| !range.is_empty()))
        .and_then(|range| range.split_once('-'))
        .ok_or(InvalidRangeError)?;

    let start: i64 = trim(start).parse().map_err(|_| InvalidRangeError)?;

    let end = trim(end);
    if end.is_empty() {
        return Ok((start, -1));
    }

    match end.parse() {
        Ok(end) if start <= end => Ok((start, end)),
        _ => Err(InvalidRangeError),
    }
}

/// Go `textproto.TrimString`.
fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\n', '\r'])
}

pub fn invalid_http_range_response() -> Response<()> {
    let mut res = Response::new(());
    *res.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
    *res.version_mut() = Version::HTTP_10;
    res
}

// The Go package has no tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_ranges() {
        for (s, expected) in [
            ("", (0, 0)),
            ("bytes=0-0", (0, 0)),
            ("bytes=0-499", (0, 499)),
            ("bytes=500-", (500, -1)),
            ("bytes= 1 - 2 ", (1, 2)),
            ("bytes=, ,5-10,20-30", (5, 10)),
            ("bytes=1-2,broken", (1, 2)),
            ("bytes=+1-+2", (1, 2)),
        ] {
            assert_eq!(parse(s), Ok(expected), "{s}");
        }
    }

    #[test]
    fn invalid_ranges() {
        for s in [
            "0-499",
            "Bytes=0-499",
            "bytes=",
            "bytes=,",
            "bytes=5",
            "bytes=-500",
            "bytes=a-5",
            "bytes=5-b",
            "bytes=10-5",
            "bytes=1--5",
            "bytes=9223372036854775808-",
            "bytes=0-9223372036854775808",
        ] {
            assert_eq!(parse(s), Err(InvalidRangeError), "{s}");
        }
    }

    #[test]
    fn invalid_range_response() {
        let res = invalid_http_range_response();
        assert_eq!(res.status(), 416);
        assert_eq!(res.version(), Version::HTTP_10);
        assert!(res.headers().is_empty());
    }
}
