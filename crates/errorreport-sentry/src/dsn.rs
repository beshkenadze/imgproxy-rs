//! The DSN of the Go SDK, which accepts others than the SDK for Rust: the
//! checks of its `NewDsn` and those of Go `url.Parse` before them.

use std::net::Ipv6Addr;
use std::ops::Range;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::escape_path;
use percent_encoding::percent_decode_str;

/// Has no `Debug`, which would show the keys.
pub(crate) struct Dsn {
    scheme: String,
    public_key: String,
    secret_key: String,
    host: String,
    port: i64,
    /// The path before the project ID, without a slash at the end.
    path: String,
    project_id: String,
}

impl Dsn {
    pub(crate) fn parse(raw: &str) -> Result<Self> {
        Self::check(raw)
            .map_err(|message| Error::text(format!("[Sentry] DsnParseError: {message}")))
    }

    fn check(raw: &str) -> std::result::Result<Self, String> {
        let url = GoUrl::parse(raw).map_err(|err| format!("invalid url: {err}"))?;

        let default_port = default_port(&url.scheme).ok_or("invalid scheme")?;
        if url.username.is_empty() {
            return Err("empty username".to_owned());
        }

        let (host, port) = split_host_port(&url.host);
        if host.is_empty() {
            return Err("empty host".to_owned());
        }
        let port = if port.is_empty() {
            default_port
        } else {
            port.parse().map_err(|_| "invalid port")?
        };

        let (path, project_id) = url.path.rsplit_once('/').unwrap_or_default();
        if project_id.is_empty() {
            return Err("empty project id".to_owned());
        }

        Ok(Self {
            host: host.to_owned(),
            port,
            path: path.to_owned(),
            project_id: project_id.to_owned(),
            scheme: url.scheme,
            public_key: url.username,
            secret_key: url.password,
        })
    }

    pub(crate) fn envelope_url(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let port = if default_port(&self.scheme) == Some(self.port) {
            String::new()
        } else {
            format!(":{}", self.port)
        };
        let path = escape_path(&format!("{}/api/{}/envelope/", self.path, self.project_id));

        format!("{}://{host}{port}{path}", self.scheme)
    }

    pub(crate) fn auth(&self, client: &str) -> String {
        let mut auth = format!(
            "Sentry sentry_version=7, sentry_client={client}, sentry_key={}",
            self.public_key
        );
        if !self.secret_key.is_empty() {
            auth.push_str(", sentry_secret=");
            auth.push_str(&self.secret_key);
        }
        auth
    }
}

fn default_port(scheme: &str) -> Option<i64> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

const REDACTED: &str = "xxxxx";

/// Where the keys are, also in a DSN that cannot be parsed.
fn user_info(raw: &str) -> Option<Range<usize>> {
    let end = raw.rfind('@')?;
    let is_scheme = |s: &str| {
        s.trim_start()
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    };
    let start = raw[..end]
        .find("://")
        .filter(|scheme_end| is_scheme(&raw[..*scheme_end]))
        .map_or(0, |scheme_end| scheme_end + 3);
    (start < end).then_some(start..end)
}

/// The DSN without its keys. A deliberate deviation from Go, which prints them.
pub(crate) fn redact(raw: &str) -> String {
    let mut raw = raw.to_owned();
    if let Some(range) = user_info(&raw) {
        raw.replace_range(range, REDACTED);
    }
    raw
}

/// Replaces what a message quotes.
fn redact_quoted(message: &str) -> String {
    match (message.find('"'), message.rfind('"')) {
        (Some(start), Some(end)) if start < end => {
            format!("{}{REDACTED}{}", &message[..=start], &message[end..])
        }
        _ => message.to_owned(),
    }
}

/// Why Go `url.Parse` rejects a URL, with the part of the URL that it names.
struct ParseError<'a> {
    url: &'a str,
    reason: String,
}

/// The parts of Go `url.URL` that a DSN needs.
#[derive(Default)]
struct GoUrl {
    scheme: String,
    username: String,
    password: String,
    host: String,
    path: String,
}

impl GoUrl {
    fn parse(raw: &str) -> std::result::Result<Self, String> {
        Self::parse_parts(raw).map_err(|ParseError { url, reason }| {
            let Some(keys) = user_info(raw) else {
                return format!("parse {url:?}: {reason}");
            };

            let redacted = redact(raw);
            // The keys can go on after a `#`, where Go cuts the URL.
            let url = if keys.end < url.len() {
                &redacted[..redacted.len() - (raw.len() - url.len())]
            } else {
                &redacted
            };
            // The reason can quote a key, but not if it is the same without the keys.
            let is_same = Self::parse_parts(&redacted).is_err_and(|err| err.reason == reason);
            let reason = if is_same {
                reason
            } else {
                redact_quoted(&reason)
            };
            format!("parse {url:?}: {reason}")
        })
    }

    fn parse_parts(raw: &str) -> std::result::Result<Self, ParseError<'_>> {
        let (url, fragment) = raw.split_once('#').unwrap_or((raw, ""));
        let parsed =
            Self::parse_without_fragment(url).map_err(|reason| ParseError { url, reason })?;
        unescape(fragment, false).map_err(|reason| ParseError { url: raw, reason })?;
        Ok(parsed)
    }

    fn parse_without_fragment(raw: &str) -> std::result::Result<Self, String> {
        if raw.bytes().any(|c| c.is_ascii_control()) {
            return Err("net/url: invalid control character in URL".to_owned());
        }

        let (scheme, rest) = split_scheme(raw)?;
        let mut url = Self {
            scheme: scheme.to_ascii_lowercase(),
            ..Self::default()
        };
        let rest = rest.split('?').next().unwrap_or_default();

        if !rest.starts_with('/') {
            if !url.scheme.is_empty() {
                return Ok(url);
            }
            if rest
                .split('/')
                .next()
                .is_some_and(|first| first.contains(':'))
            {
                return Err("first path segment in URL cannot contain colon".to_owned());
            }
        }

        let has_authority = !url.scheme.is_empty() || !rest.starts_with("///");
        let path = match rest.strip_prefix("//").filter(|_| has_authority) {
            Some(rest) => {
                let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
                url.parse_authority(authority)?;
                path
            }
            None => rest,
        };
        url.path = unescape(path, false)?;
        Ok(url)
    }

    fn parse_authority(&mut self, authority: &str) -> std::result::Result<(), String> {
        let (user, host) = authority.rsplit_once('@').unwrap_or(("", authority));
        self.host = parse_host(&self.scheme, host)?;

        let is_valid = |c: char| c.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(c);
        if !user.chars().all(is_valid) {
            return Err("net/url: invalid userinfo".to_owned());
        }
        let (username, password) = user.split_once(':').unwrap_or((user, ""));
        self.username = unescape(username, false)?;
        self.password = unescape(password, false)?;
        Ok(())
    }
}

fn split_scheme(raw: &str) -> std::result::Result<(&str, &str), String> {
    let end = raw
        .find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
        .filter(|end| raw[*end..].starts_with(':'));

    match end {
        Some(0) => Err("missing protocol scheme".to_owned()),
        Some(end) if raw.starts_with(|c: char| c.is_ascii_alphabetic()) => {
            Ok((&raw[..end], &raw[end + 1..]))
        }
        _ => Ok(("", raw)),
    }
}

fn parse_host(scheme: &str, host: &str) -> std::result::Result<String, String> {
    let check_port = |port: &str| {
        if is_optional_port(port) {
            Ok(())
        } else {
            Err(format!("invalid port {port:?} after host"))
        }
    };

    match host.rfind('[') {
        Some(0) => {
            let end = host.rfind(']').ok_or("missing ']' in host")?;
            check_port(&host[end + 1..])?;

            let (address, zone) = match host[1..end].split_once("%25") {
                Some((address, zone)) => (address, format!("%{}", unescape(zone, false)?)),
                None => (&host[1..end], String::new()),
            };
            let address = unescape(address, true)?;
            if address.parse::<Ipv6Addr>().is_err() {
                return Err(if address.parse::<std::net::Ipv4Addr>().is_ok() {
                    "invalid IP-literal".to_owned()
                } else {
                    format!("invalid host: ParseAddr({address:?}): unable to parse IP")
                });
            }
            Ok(format!("[{address}{zone}]{}", &host[end + 1..]))
        }
        Some(_) => Err("invalid IP-literal".to_owned()),
        None => {
            // Go is strict about several colons only for these schemes.
            let colon = if default_port(scheme).is_some() {
                host.find(':')
            } else {
                host.rfind(':')
            };
            check_port(colon.map_or("", |colon| &host[colon..]))?;
            unescape(host, true)
        }
    }
}

fn is_optional_port(port: &str) -> bool {
    port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|port| port.bytes().all(|c| c.is_ascii_digit()))
}

/// Go `URL.Hostname` and `URL.Port`.
fn split_host_port(host: &str) -> (&str, &str) {
    let (host, port) = match host.rfind(':') {
        Some(colon) if is_optional_port(&host[colon..]) => (&host[..colon], &host[colon + 1..]),
        _ => (host, ""),
    };
    let without_brackets = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'));
    (without_brackets.unwrap_or(host), port)
}

/// In a host only bytes above ASCII, and the percent sign, may be escaped.
fn unescape(s: &str, is_host: bool) -> std::result::Result<String, String> {
    let bytes = s.as_bytes();
    let mut i = 0;

    while let Some(&c) = bytes.get(i) {
        if c == b'%' {
            let escape = &bytes[i..bytes.len().min(i + 3)];
            let is_hex = escape.len() == 3 && escape[1..].iter().all(u8::is_ascii_hexdigit);
            let is_ascii = is_hex && escape[1] < b'8' && escape != b"%25";
            if !is_hex || (is_host && is_ascii) {
                return Err(format!(
                    "invalid URL escape {:?}",
                    String::from_utf8_lossy(escape)
                ));
            }
            i += 3;
            continue;
        }

        let c = char::from(c);
        if is_host
            && c.is_ascii()
            && !c.is_ascii_alphanumeric()
            && !"-_.~!$&'()*+,;=:[]<>\"".contains(c)
        {
            return Err(format!(
                "invalid character {:?} in host name",
                c.to_string()
            ));
        }
        i += 1;
    }
    Ok(percent_decode_str(s).decode_utf8_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases and the results come from the Go SDK:
    /// `errorreport-common/testdata/gen-dsn/main.go`. The port hides the keys.
    #[test]
    fn accepts_and_rejects_what_go_does() {
        let cases = include_str!("../../errorreport-common/testdata/dsn.json");
        let cases: Vec<serde_json::Value> = serde_json::from_str(cases).unwrap();
        assert!(cases.len() > 40);

        for case in cases {
            let raw = case["dsn"].as_str().unwrap();
            match Dsn::parse(raw) {
                Ok(dsn) => {
                    assert_eq!(case["error"], "", "{raw}");
                    assert_eq!(dsn.envelope_url(), case["url"], "{raw}");
                    assert_eq!(dsn.public_key, case["public_key"], "{raw}");
                    assert_eq!(dsn.secret_key, case["secret_key"], "{raw}");
                }
                Err(err) => {
                    let mut expected = case["error"].as_str().unwrap().to_owned();
                    for key in ["key", "k%4", "k y"] {
                        expected = expected.replace(&format!("://{key}@"), "://xxxxx@");
                    }
                    // Here the reason quotes the key.
                    if raw.contains("k%4@") {
                        expected = expected.replace("\"%4\"", "\"xxxxx\"");
                    }
                    assert_eq!(err.to_string(), expected, "{raw}");
                }
            }
        }
    }

    #[test]
    fn errors_do_not_show_the_keys() {
        for (raw, expected) in [
            (
                "https://PUBKEY:SUPERSECRET@example.com/%zz",
                r#"parse "https://xxxxx@example.com/%zz": invalid URL escape "%zz""#,
            ),
            (
                "https://PUBKEY:SUPERSECRET@example.com/7#%zz",
                r#"parse "https://xxxxx@example.com/7#%zz": invalid URL escape "%zz""#,
            ),
            (
                "https://PUBKEY@example.com/%zz",
                r#"parse "https://xxxxx@example.com/%zz": invalid URL escape "%zz""#,
            ),
            (
                "https://PUBKEY:SUPER@SECRET@example.com/%zz",
                r#"parse "https://xxxxx@example.com/%zz": invalid URL escape "%zz""#,
            ),
            (
                "PUBKEY:SUPERSECRET@example.com/7#%zz",
                r#"parse "xxxxx@example.com/7#%zz": invalid URL escape "%zz""#,
            ),
            (
                "//PUBKEY:SUPERSECRET@example.com/%zz",
                r#"parse "xxxxx@example.com/%zz": invalid URL escape "%zz""#,
            ),
            // The reason names a part of a key.
            (
                "https://PUBKEY:%SUPERSECRET@example.com/7",
                r#"parse "https://xxxxx@example.com/7": invalid URL escape "xxxxx""#,
            ),
            (
                "https://PUBKEY:SUPER/SECRET@example.com/7",
                r#"parse "https://xxxxx@example.com/7": invalid port "xxxxx" after host"#,
            ),
            // Go cuts the URL inside the key.
            (
                "https://PUBKEY:SUPER#SECRET@example.com/7",
                r#"parse "https://xxxxx@example.com/7": invalid port "xxxxx" after host"#,
            ),
            (
                "https://PUBKEY:SUPER@x y#SECRET@example.com/7",
                r#"parse "https://xxxxx@example.com/7": invalid character "xxxxx" in host name"#,
            ),
        ] {
            let err = Dsn::parse(raw).err().unwrap();
            for message in [err.to_string(), format!("{err:?}")] {
                for key in ["PUBKEY", "SUPER", "SECRET"] {
                    assert!(!message.contains(key), "{message}");
                }
            }
            assert_eq!(
                err.to_string(),
                format!("[Sentry] DsnParseError: invalid url: {expected}")
            );
        }
    }
}
