use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use percent_encoding::percent_decode_str;
use time::{Duration, OffsetDateTime};

use crate::Cookie;

/// Go `PublicSuffixList`: returns the public suffix of a domain.
pub type PublicSuffix = fn(&str) -> Option<&str>;

/// The parts of a URL that the jar looks at.
#[derive(Clone, Debug, Default)]
pub struct Target {
    scheme: String,
    host: String,
    /// Not always UTF-8.
    path: Vec<u8>,
}

impl Target {
    /// `host` has the port, as in Go's `URL.Host`. The jar compares unescaped
    /// paths.
    pub fn new(scheme: &str, host: &str, escaped_path: &str) -> Self {
        Self {
            scheme: scheme.to_owned(),
            host: host.to_owned(),
            path: percent_decode_str(escaped_path).collect(),
        }
    }

    /// The canonical host name; `None` if the jar does not handle the URL.
    fn canonical_host(&self) -> Option<String> {
        matches!(self.scheme.as_str(), "http" | "https")
            .then(|| canonical_host(&self.host))
            .flatten()
    }
}

#[derive(Debug)]
struct Entry {
    /// The [`jar_key`] of the host that set the cookie.
    key: String,
    name: String,
    value: String,
    quoted: bool,
    domain: String,
    host_only: bool,
    path: Vec<u8>,
    secure: bool,
    /// `None` for a session cookie.
    expires: Option<OffsetDateTime>,
}

/// Go `cookiejar.Jar`.
#[derive(Debug)]
pub struct Jar {
    /// Their order stands for their creation time.
    entries: Mutex<Vec<Entry>>,
    public_suffix: Option<PublicSuffix>,
}

impl Jar {
    /// Without a list of public suffixes, a host can set a cookie for its
    /// top-level domain.
    pub fn new(public_suffix: Option<PublicSuffix>) -> Self {
        Self {
            entries: Mutex::default(),
            public_suffix,
        }
    }

    /// The cookies to send to `target`.
    pub fn cookies(&self, target: &Target) -> Vec<Cookie> {
        self.cookies_at(target, OffsetDateTime::now_utc())
    }

    pub fn set_cookies(&self, target: &Target, cookies: Vec<Cookie>) {
        self.set_cookies_at(target, cookies, OffsetDateTime::now_utc());
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cookies_at(&self, target: &Target, now: OffsetDateTime) -> Vec<Cookie> {
        let Some(host) = target.canonical_host() else {
            return Vec::new();
        };
        let key = self.jar_key(&host);
        let https = target.scheme == "https";
        let path = match target.path.as_slice() {
            b"" => b"/",
            path => path,
        };

        let mut entries = self.lock();
        entries.retain(|e| e.expires.is_none_or(|expires| expires > now));

        let mut selected: Vec<&Entry> = entries
            .iter()
            .filter(|e| {
                e.key == key && e.domain_match(&host) && e.path_match(path) && e.secure_match(https)
            })
            .collect();
        selected.sort_by(|a, b| b.path.cmp(&a.path));

        selected
            .into_iter()
            .map(|e| Cookie {
                name: e.name.clone(),
                value: e.value.clone(),
                quoted: e.quoted,
                ..Cookie::default()
            })
            .collect()
    }

    fn set_cookies_at(&self, target: &Target, cookies: Vec<Cookie>, now: OffsetDateTime) {
        let Some(host) = target.canonical_host() else {
            return;
        };
        let key = self.jar_key(&host);
        let mut entries = self.lock();

        for c in cookies {
            let Some((domain, host_only)) = self.domain_and_type(&host, &c.domain) else {
                continue;
            };
            let path = if c.path.starts_with('/') {
                c.path.into_bytes()
            } else {
                default_path(&target.path).to_owned()
            };

            let same = entries.iter().position(|e| {
                e.key == key && e.domain == domain && e.path == path && e.name == c.name
            });

            // Max-Age takes precedence over Expires.
            let (expires, remove) = match c.max_age {
                0 => (c.expires, c.expires.is_some_and(|expires| expires <= now)),
                max_age if max_age < 0 => (None, true),
                max_age => {
                    // Go multiplies nanoseconds in an int64, which wraps.
                    let nanos = max_age.wrapping_mul(1_000_000_000);
                    (Some(now + Duration::nanoseconds(nanos)), false)
                }
            };

            if remove {
                if let Some(i) = same {
                    entries.remove(i);
                }
                continue;
            }

            let entry = Entry {
                key: key.to_owned(),
                name: c.name,
                value: c.value,
                quoted: c.quoted,
                domain,
                host_only,
                path,
                secure: c.secure,
                expires,
            };
            match same {
                Some(i) => entries[i] = entry,
                None => entries.push(entry),
            }
        }
    }

    /// The eTLD+1 of the host, or the host if it is an IP address or a public
    /// suffix. Without a list it is the last two labels. Cookies are not shared
    /// between keys, even if their domain matches: with a list, a cookie of
    /// `amazonaws.com` is not sent to `bucket.s3.amazonaws.com`, because
    /// `s3.amazonaws.com` is a public suffix.
    fn jar_key<'a>(&self, host: &'a str) -> &'a str {
        if is_ip(host) {
            return host;
        }

        let rest = match self.public_suffix {
            Some(public_suffix) => public_suffix(host)
                .and_then(|suffix| host.strip_suffix(suffix))
                .and_then(|rest| rest.strip_suffix('.')),
            // Go skips the character before the dot, so an empty label
            // does not count as the second one.
            None => host
                .rfind('.')
                .and_then(|dot| dot.checked_sub(1))
                .map(|end| &host[..end]),
        };

        match rest {
            Some(rest) => &host[rest.rfind('.').map_or(0, |i| i + 1)..],
            None => host,
        }
    }

    /// The domain of a cookie and whether it is a host-only cookie; `None` if
    /// `host` may not set a cookie for `domain`.
    fn domain_and_type(&self, host: &str, domain: &str) -> Option<(String, bool)> {
        if domain.is_empty() {
            return Some((host.to_owned(), true));
        }

        if is_ip(host) {
            return (host == domain).then(|| (host.to_owned(), true));
        }

        let domain = domain.strip_prefix('.').unwrap_or(domain);
        if domain.is_empty()
            || domain.starts_with('.')
            || domain.ends_with('.')
            || !domain.is_ascii()
        {
            return None;
        }
        let domain = domain.to_ascii_lowercase();

        let is_public_suffix = self
            .public_suffix
            .and_then(|public_suffix| public_suffix(&domain))
            .is_some_and(|suffix| !has_dot_suffix(&domain, suffix));
        if is_public_suffix {
            return (host == domain).then_some((domain, true));
        }

        (host == domain || has_dot_suffix(host, &domain)).then_some((domain, false))
    }
}

impl Entry {
    fn domain_match(&self, host: &str) -> bool {
        self.domain == host || !self.host_only && has_dot_suffix(host, &self.domain)
    }

    fn path_match(&self, request_path: &[u8]) -> bool {
        request_path
            .strip_prefix(self.path.as_slice())
            .is_some_and(|rest| {
                rest.is_empty() || self.path.ends_with(b"/") || rest.starts_with(b"/")
            })
    }

    /// Localhost counts as secure without HTTPS, as in browsers.
    fn secure_match(&self, https: bool) -> bool {
        !self.secure
            || https
            || is_localhost(&self.domain)
            || self
                .domain
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }
}

fn is_localhost(host: &str) -> bool {
    host.rsplit('.')
        .next()
        .is_some_and(|label| label.eq_ignore_ascii_case("localhost"))
}

fn has_dot_suffix(s: &str, suffix: &str) -> bool {
    s.strip_suffix(suffix)
        .is_some_and(|rest| rest.ends_with('.'))
}

/// The host name without the port and the trailing dot, in ASCII lowercase.
fn canonical_host(host: &str) -> Option<String> {
    let host = strip_port(host)?;
    let host = host.strip_suffix('.').unwrap_or(host);

    let labels: Option<Vec<String>> = host
        .split('.')
        .map(|label| {
            if label.is_ascii() {
                Some(label.to_ascii_lowercase())
            } else {
                idna::punycode::encode_str(label)
                    .map(|encoded| format!("xn--{}", encoded.to_ascii_lowercase()))
            }
        })
        .collect();

    Some(labels?.join("."))
}

/// `None` if Go's `net.SplitHostPort` fails. An IPv6 address without a port
/// keeps its brackets, as in Go.
fn strip_port(host: &str) -> Option<&str> {
    let has_port = match host.matches(':').count() {
        0 => false,
        1 => true,
        _ => host.starts_with('[') && host.contains("]:"),
    };
    if !has_port {
        return Some(host);
    }

    let (name, port) = host.rsplit_once(':')?;
    let name = match name.strip_prefix('[') {
        Some(name) => name.strip_suffix(']')?,
        None => name,
    };

    let brackets = ['[', ']'];
    (!name.contains(brackets) && !port.contains(brackets)).then_some(name)
}

fn is_ip(host: &str) -> bool {
    host.contains([':', '%']) || host.parse::<IpAddr>().is_ok()
}

/// The directory part of a URL path (RFC 6265, section 5.1.4).
fn default_path(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|b| *b == b'/') {
        Some(i) if i > 0 && path.starts_with(b"/") => &path[..i],
        _ => b"/",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(url: &str) -> Target {
        let (scheme, rest) = url.split_once("://").unwrap();
        let (host, path) = rest.split_at(rest.find('/').unwrap());
        Target::new(scheme, host, path)
    }

    fn with_list() -> Jar {
        Jar::new(Some(psl::suffix_str))
    }

    /// Whether a cookie set by `from` is sent to `to`.
    fn is_sent(jar: &Jar, from: &str, set_cookie: &str, to: &str) -> bool {
        let cookie = Cookie::parse_set_cookie(set_cookie).unwrap();
        jar.set_cookies(&target(from), vec![cookie]);
        !jar.cookies(&target(to)).is_empty()
    }

    /// The expected values are the output of Go's `cookiejar`.
    #[test]
    fn matches_go_cookiejar() {
        for (from, set_cookie, to, expected) in [
            (
                "http://www.ex.com/a/b",
                "a=1",
                "http://www.ex.com/a/c",
                true,
            ),
            (
                "http://www.ex.com/a/b",
                "a=1",
                "http://www.ex.com/ab",
                false,
            ),
            ("http://www.ex.com/a/b", "a=1", "http://www.ex.com/a", true),
            ("http://www.ex.com/", "a=1", "http://img.ex.com/", false),
            (
                "http://www.ex.com/",
                "a=1; domain=ex.com",
                "http://img.ex.com/",
                true,
            ),
            (
                "http://www.ex.com/",
                "a=1; domain=other.com",
                "http://other.com/",
                false,
            ),
            (
                "http://www.ex.com/",
                "a=1; secure",
                "http://www.ex.com/",
                false,
            ),
            (
                "http://www.ex.com/",
                "a=1; secure",
                "https://www.ex.com/",
                true,
            ),
            (
                "http://localhost:1/",
                "a=1; secure",
                "http://localhost:2/",
                true,
            ),
            (
                "http://127.0.0.1/",
                "a=1; secure",
                "http://127.0.0.1/",
                true,
            ),
            (
                "http://127.0.0.1/",
                "a=1; domain=127.0.0.1",
                "http://127.0.0.1/",
                true,
            ),
            (
                "http://127.0.0.1/",
                "a=1; domain=.127.0.0.1",
                "http://127.0.0.1/",
                false,
            ),
            ("http://[::1]:82/", "a=1", "http://[::1]:81/", true),
            ("http://[::1]/", "a=1", "http://[::1]:81/", false),
            ("http://EX.com./", "a=1", "http://ex.com/", true),
            ("http://ex.com/", "a=1; max-age=0", "http://ex.com/", false),
            (
                "http://ex.com/",
                "a=1; domain=ex.com.",
                "http://ex.com/",
                false,
            ),
            (
                "http://bücher.example/",
                "a=1",
                "http://xn--bcher-kva.example/",
                true,
            ),
            ("ftp://ex.com/", "a=1", "http://ex.com/", false),
            (
                "http://ex.com/a%20b/c",
                "a=1",
                "http://ex.com/a%20b/d",
                true,
            ),
        ] {
            assert_eq!(
                is_sent(&with_list(), from, set_cookie, to),
                expected,
                "{from} {set_cookie} {to}"
            );
        }
    }

    /// Go looks only at the cookies of hosts with the same eTLD+1.
    #[test]
    fn cookies_stay_within_etld_plus_one() {
        const DOMAIN: &str = "a=1; domain=amazonaws.com";
        const WWW: &str = "https://www.amazonaws.com/";
        const BUCKET: &str = "https://bucket.s3.amazonaws.com/";

        for (from, set_cookie, to, expected) in [
            (WWW, DOMAIN, BUCKET, false),
            (WWW, DOMAIN, "https://s3.amazonaws.com/", false),
            (WWW, DOMAIN, "https://img.amazonaws.com/", true),
            (BUCKET, DOMAIN, BUCKET, true),
            (BUCKET, DOMAIN, WWW, false),
            (
                "https://a.bucket.s3.amazonaws.com/",
                "a=1; domain=bucket.s3.amazonaws.com",
                "https://b.bucket.s3.amazonaws.com/",
                true,
            ),
        ] {
            assert_eq!(
                is_sent(&with_list(), from, set_cookie, to),
                expected,
                "{from} {set_cookie} {to}"
            );
        }
    }

    /// The expected values are the output of Go's `cookiejar.New(nil)`.
    #[test]
    fn matches_go_cookiejar_without_a_list() {
        for (from, set_cookie, to, expected) in [
            (
                "https://a.example/",
                "a=1; domain=example",
                "https://b.example/",
                false,
            ),
            (
                "https://a.example/",
                "a=1; domain=example",
                "https://a.example/",
                true,
            ),
            (
                "https://a.example/",
                "a=1; domain=example",
                "https://x.a.example/",
                true,
            ),
            (
                "https://a.example/",
                "a=1; domain=example",
                "https://example/",
                false,
            ),
            (
                "https://example/",
                "a=1; domain=example",
                "https://example/",
                true,
            ),
            (
                "https://example/",
                "a=1; domain=example",
                "https://a.example/",
                false,
            ),
            (
                "https://a.example/",
                "a=1; domain=.example",
                "https://a.example/",
                true,
            ),
            (
                "https://x.a.example/",
                "a=1; domain=a.example",
                "https://y.a.example/",
                true,
            ),
            (
                "https://x.a.co.uk/",
                "a=1; domain=co.uk",
                "https://y.b.co.uk/",
                true,
            ),
            (
                "https://x.a.co.uk/",
                "a=1; domain=uk",
                "https://y.b.co.uk/",
                true,
            ),
            (
                "https://x.a.co.uk/",
                "a=1; domain=uk",
                "https://y.b.org.uk/",
                false,
            ),
            (
                "https://www.amazonaws.com/",
                "a=1; domain=amazonaws.com",
                "https://b.s3.amazonaws.com/",
                true,
            ),
            ("https://a..c/", "a=1; domain=c", "https://a..c/", true),
            ("https://a..c/", "a=1; domain=c", "https://b..c/", false),
            ("https://.a.c/", "a=1; domain=a.c", "https://a.c/", true),
            ("https://.c/", "a=1; domain=c", "https://c/", false),
            (
                "https://a.example/",
                "a=1; domain=b.example",
                "https://b.example/",
                false,
            ),
            (
                "https://a.example/",
                "a=1; domain=example.",
                "https://a.example/",
                false,
            ),
            (
                "http://10.0.0.1/",
                "a=1; domain=0.1",
                "http://10.0.0.1/",
                false,
            ),
            ("http://10.0.0.1/", "a=1", "http://10.0.0.1/", true),
            ("http://10.0.0.1/", "a=1", "http://20.0.0.1/", false),
        ] {
            assert_eq!(
                is_sent(&Jar::new(None), from, set_cookie, to),
                expected,
                "{from} {set_cookie} {to}"
            );
        }
    }

    #[test]
    fn paths_are_compared_as_bytes() {
        for (from, to, expected) in [
            ("http://ex.com/%FF/image", "http://ex.com/%FE/other", false),
            ("http://ex.com/%FF/image", "http://ex.com/%FF/other", true),
            ("http://ex.com/%FF/image", "http://ex.com/%FF", true),
            ("http://ex.com/%C3%A9/image", "http://ex.com/é/other", true),
        ] {
            assert_eq!(
                is_sent(&with_list(), from, "a=1", to),
                expected,
                "{from} {to}"
            );
        }
    }

    /// The expected values are the output of Go's `net.SplitHostPort`.
    #[test]
    fn port_is_stripped_like_in_go() {
        for (host, expected) in [
            ("example.com", Some("example.com")),
            ("example.com:", Some("example.com")),
            (":80", Some("")),
            ("[example.com]:80", Some("example.com")),
            ("[::1]:80", Some("::1")),
            ("[::1]", Some("[::1]")),
            ("a:80:81", Some("a:80:81")),
            ("example.com:80]", None),
            ("example.com:80[", None),
            ("[example.com:80", None),
            ("example.com]:80", None),
            ("exam[ple.com:80", None),
            ("[example.com]x:80", None),
            ("[example.com]:80:81", None),
            ("[::1]:80]", None),
            ("[[::1]:80", None),
            ("[::1]x]:80", None),
        ] {
            assert_eq!(strip_port(host), expected, "{host}");
        }
    }

    #[test]
    fn unicode_host_is_encoded() {
        assert_eq!(
            canonical_host("bücher.EXAMPLE:80").as_deref(),
            Some("xn--bcher-kva.example")
        );
    }

    #[test]
    fn expiration() {
        let start = OffsetDateTime::UNIX_EPOCH;
        let target = target("http://ex.com/");
        let jar = with_list();

        let set = |line: &str| vec![Cookie::parse_set_cookie(line).unwrap()];
        jar.set_cookies_at(&target, set("a=1; max-age=10"), start);
        jar.set_cookies_at(
            &target,
            set("b=1; expires=Thu, 01 Jan 1970 00:00:20 GMT"),
            start,
        );

        let count = |secs| {
            jar.cookies_at(&target, start + Duration::seconds(secs))
                .len()
        };
        assert_eq!(count(9), 2);
        assert_eq!(count(10), 1);
        assert_eq!(count(20), 0);
    }

    /// A public suffix accepts no domain cookies, except as a host cookie.
    #[test]
    fn public_suffixes() {
        for (host, domain, expected) in [
            // ICANN suffix
            ("www.a.co.uk", "co.uk", None),
            ("www.a.co.uk", "a.co.uk", Some(("a.co.uk", false))),
            // private suffix
            ("a.github.io", "github.io", None),
            ("github.io", "github.io", Some(("github.io", true))),
            // wildcard rule and its exception
            ("a.b.ck", "b.ck", None),
            ("a.www.ck", "www.ck", Some(("www.ck", false))),
            // not in the list: the last label is the suffix
            ("a.b.unlisted", "unlisted", None),
            ("a.b.unlisted", "b.unlisted", Some(("b.unlisted", false))),
            ("intranet", "intranet", Some(("intranet", true))),
            // punycode
            ("a.xn--55qx5d.cn", "xn--55qx5d.cn", None),
        ] {
            let expected = expected.map(|(domain, host_only)| (domain.to_owned(), host_only));
            assert_eq!(
                with_list().domain_and_type(host, domain),
                expected,
                "{host} {domain}"
            );
        }
    }
}
