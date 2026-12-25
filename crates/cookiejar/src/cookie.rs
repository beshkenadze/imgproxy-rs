//! The parts of Go's `net/http/cookie.go` that a cookie jar needs.

use http::HeaderMap;
use http::header::{COOKIE, HeaderName, SET_COOKIE};
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};

const MAX_COOKIES: usize = 3000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Whether the value was in double quotes.
    pub quoted: bool,
    pub path: String,
    pub domain: String,
    /// 0 if there is no `Max-Age`, negative to delete the cookie.
    pub max_age: i64,
    pub expires: Option<OffsetDateTime>,
    pub secure: bool,
}

impl Cookie {
    /// Go `ParseSetCookie`; `None` on a syntax error.
    pub(crate) fn parse_set_cookie(line: &str) -> Option<Self> {
        let mut parts = line.split(';').map(trim);

        let (name, value) = parts.next()?.split_once('=')?;
        let mut cookie = Self::parse_pair(name, value)?;

        for part in parts {
            let (attr, val) = part.split_once('=').unwrap_or((part, ""));
            if !is_valid_value(val) {
                continue;
            }

            match attr.to_ascii_lowercase().as_str() {
                "secure" => cookie.secure = true,
                "domain" => cookie.domain = val.to_owned(),
                "path" => cookie.path = val.to_owned(),
                "expires" => cookie.expires = parse_expires(val),
                "max-age" => match val.parse::<i64>() {
                    Ok(0) => cookie.max_age = -1,
                    Ok(secs) if !val.starts_with('0') => cookie.max_age = secs.max(-1),
                    _ => {}
                },
                _ => {}
            }
        }

        Some(cookie)
    }

    fn parse_pair(name: &str, value: &str) -> Option<Self> {
        let name = trim(name);
        if !is_token(name) {
            return None;
        }

        let unquoted = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'));
        let value = unquoted.unwrap_or(value);

        is_valid_value(value).then(|| Self {
            name: name.to_owned(),
            value: value.to_owned(),
            quoted: unquoted.is_some(),
            ..Self::default()
        })
    }

    /// `name=value` as Go's `Request.AddCookie` writes it. Drops the bytes
    /// that would break the header, which only a cookie that was not parsed
    /// from a header can have.
    pub fn to_pair(&self) -> String {
        let name = self.name.replace(['\r', '\n'], "-");
        let value: String = self
            .value
            .chars()
            .filter(|c| u8::try_from(*c).is_ok_and(is_valid_value_byte))
            .collect();

        if self.quoted || value.contains([' ', ',']) {
            format!("{name}=\"{value}\"")
        } else {
            format!("{name}={value}")
        }
    }
}

/// Go `Request.Cookies`: skips malformed cookies.
pub fn read_cookies(headers: &HeaderMap) -> Vec<Cookie> {
    let lines = header_lines(headers, COOKIE);

    let count: usize = lines.iter().map(|line| line.split(';').count()).sum();
    if count > MAX_COOKIES {
        return Vec::new();
    }

    lines
        .iter()
        .flat_map(|line| line.split(';'))
        .filter_map(|part| {
            let part = trim(part);
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            Cookie::parse_pair(name, value)
        })
        .collect()
}

/// Go `Response.Cookies`: skips malformed cookies.
pub fn read_set_cookies(headers: &HeaderMap) -> Vec<Cookie> {
    let lines = header_lines(headers, SET_COOKIE);
    if lines.len() > MAX_COOKIES {
        return Vec::new();
    }

    lines
        .iter()
        .filter_map(|line| Cookie::parse_set_cookie(line))
        .collect()
}

/// The conversion is lossy: a replacement character is as invalid in a cookie
/// as the byte it stands for.
fn header_lines(headers: &HeaderMap, name: HeaderName) -> Vec<String> {
    headers
        .get_all(name)
        .iter()
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .collect()
}

fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}

fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn is_valid_value(s: &str) -> bool {
    s.bytes().all(is_valid_value_byte)
}

fn is_valid_value_byte(b: u8) -> bool {
    (0x20..0x7f).contains(&b) && !b"\";\\".contains(&b)
}

/// Go parses the layouts "Mon, 02 Jan 2006 15:04:05 MST" and
/// "Mon, 02-Jan-2006 15:04:05 MST". It takes an unknown time zone for UTC.
fn parse_expires(val: &str) -> Option<OffsetDateTime> {
    const SPACES: &[BorrowedFormatItem<'_>] = format_description!(
        "[weekday repr:short case_sensitive:false], [day] [month repr:short case_sensitive:false] [year] [hour]:[minute]:[second]"
    );
    const DASHES: &[BorrowedFormatItem<'_>] = format_description!(
        "[weekday repr:short case_sensitive:false], [day]-[month repr:short case_sensitive:false]-[year] [hour]:[minute]:[second]"
    );

    let (date_time, zone) = val.rsplit_once(' ')?;
    if !(3..=5).contains(&zone.len()) || !zone.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }

    let (date_time, nanos) = split_fraction(date_time);

    PrimitiveDateTime::parse(date_time, SPACES)
        .or_else(|_| PrimitiveDateTime::parse(date_time, DASHES))
        .ok()
        .map(|t| t.assume_utc() + time::Duration::nanoseconds(nanos))
}

/// Go's `time.Parse` takes a fraction after the seconds, with a period or a
/// comma, also when the layout has none. It keeps nine digits of it.
fn split_fraction(date_time: &str) -> (&str, i64) {
    let digits = date_time
        .bytes()
        .rev()
        .take_while(u8::is_ascii_digit)
        .count();
    let start = date_time.len() - digits;

    if digits == 0 || start == 0 || !matches!(date_time.as_bytes()[start - 1], b'.' | b',') {
        return (date_time, 0);
    }

    let nanos = date_time[start..]
        .bytes()
        .chain(std::iter::repeat(b'0'))
        .take(9)
        .fold(0, |nanos, digit| nanos * 10 + i64::from(digit - b'0'));

    (&date_time[..start - 1], nanos)
}

// The expected values are the output of Go's `net/http`.
#[cfg(test)]
mod tests {
    use http::HeaderValue;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn request_cookies() {
        let mut headers = HeaderMap::new();
        for line in [
            b"a=1; b=\"q v\"; ;bad name=1; c; d=x\"y; e = z ;f=a,b" as &[u8],
            b"g=1=2; h=\xff; i=\"; j=\"\"",
        ] {
            headers.append(COOKIE, HeaderValue::from_bytes(line).unwrap());
        }

        let pairs: Vec<String> = read_cookies(&headers).iter().map(Cookie::to_pair).collect();
        assert_eq!(
            pairs.join("; "),
            "a=1; b=\"q v\"; c=; e=\" z\"; f=\"a,b\"; g=1=2; j=\"\""
        );
    }

    #[test]
    fn too_many_cookies() {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, vec!["a=1"; 3000].join(";").parse().unwrap());
        assert_eq!(read_cookies(&headers).len(), 3000);
        headers.append(COOKIE, "a=1".parse().unwrap());
        assert!(read_cookies(&headers).is_empty());
    }

    #[test]
    fn set_cookie() {
        let a = || Cookie {
            name: "a".to_owned(),
            value: "1".to_owned(),
            ..Cookie::default()
        };
        let max_age = |max_age| Some(Cookie { max_age, ..a() });
        let expires = Some(Cookie {
            expires: Some(datetime!(2020-01-01 0:00 UTC)),
            ..a()
        });

        for (line, expected) in [
            (
                "a=1; Path=/x; Domain=.Ex.com; Max-Age=10; Secure; HttpOnly",
                Some(Cookie {
                    path: "/x".to_owned(),
                    domain: ".Ex.com".to_owned(),
                    max_age: 10,
                    secure: true,
                    ..a()
                }),
            ),
            ("a=1; max-age=0", max_age(-1)),
            ("a=1; max-age=010", max_age(0)),
            ("a=1; max-age=-5", max_age(-1)),
            ("a=1; max-age=x", max_age(0)),
            ("a=1;max-age=+5", max_age(5)),
            (
                "a=1; expires=Wed, 01 Jan 2020 00:00:00 GMT",
                expires.clone(),
            ),
            (
                "a=1; expires=Wed, 01-Jan-2020 00:00:00 GMT",
                expires.clone(),
            ),
            (
                "a=1; expires=Thu, 01 Jan 2020 00:00:00 GMT",
                expires.clone(),
            ),
            ("a=1; expires=Wed, 01 Jan 2020 00:00:00 PST", expires),
            (
                "a=1; expires=Wed, 01 Jan 2020 00:00:00.5 GMT",
                Some(Cookie {
                    expires: Some(datetime!(2020-01-01 0:00:00.5 UTC)),
                    ..a()
                }),
            ),
            (
                "a=1; expires=Wed, 01-Jan-2020 00:00:00,0000000019 GMT",
                Some(Cookie {
                    expires: Some(datetime!(2020-01-01 0:00:00.000000001 UTC)),
                    ..a()
                }),
            ),
            ("a=1; expires=Wed, 01 Jan 2020 00:00:00. GMT", Some(a())),
            ("a=1; expires=nope", Some(a())),
            ("a=1; expires=Wed, 1 Jan 2020 00:00:00 GMT", Some(a())),
            ("a=1; expires=wed, 01 jan 2020 00:00:00 gmt", Some(a())),
            (
                " a =\"x\" ; path=\"/q\"",
                Some(Cookie {
                    value: "x".to_owned(),
                    quoted: true,
                    ..a()
                }),
            ),
            ("a=1; domain", Some(a())),
            ("a", None),
            ("=1", None),
            ("", None),
        ] {
            assert_eq!(Cookie::parse_set_cookie(line), expected, "{line}");
        }
    }
}
