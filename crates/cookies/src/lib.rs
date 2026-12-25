//! Port of the Go `cookies` package: passes the cookies of the user request on
//! to the image source.
//!
//! [`CookieJar`] implements `imgproxy_fetcher::CookieJar`, so it can be given to
//! `Fetcher::build_request`.

mod config;
mod jar;

use http::Request;
use http::header::HOST;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_cookiejar::{Target, read_cookies};
use imgproxy_httpheaders::{X_FORWARDED_HOST, X_FORWARDED_PORT, X_FORWARDED_PROTO};
use url::{ParseError, Url};

pub use config::*;
pub use imgproxy_cookiejar::Cookie;
pub use jar::CookieJar;

#[derive(Debug)]
pub struct Cookies {
    base: Option<Target>,
    config: Config,
}

impl Cookies {
    pub fn new(config: Config) -> Result<Self> {
        config.validate()?;

        let base = match config.cookie_base_url.as_str() {
            "" => None,
            raw => Some(parse_base_url(raw).map_err(|err| {
                Error::text(format!("can't parse cookie base URL: parse {raw:?}: {err}"))
            })?),
        };

        Ok(Self { base, config })
    }

    /// Creates a jar with the cookies of the user request; `None` if cookie
    /// passthrough is disabled.
    pub fn jar_from_request<B>(&self, req: &Request<B>) -> Option<CookieJar> {
        if !self.config.cookie_passthrough {
            return None;
        }

        let cookies = read_cookies(req.headers());

        if self.config.cookie_passthrough_all {
            let jar = CookieJar::passthrough_all();
            jar.set_cookies_for(&Target::default(), cookies);
            return Some(jar);
        }

        let jar = CookieJar::standard();
        if let Some(base) = &self.base {
            jar.set_cookies_for(base, cookies);
        } else if let Some(base) = base_from_request(req) {
            jar.set_cookies_for(&base, cookies);
        }

        Some(jar)
    }
}

/// `url::Url` rejects the relative URLs that Go accepts. They have no scheme,
/// so the jar ignores the cookies that are set for them.
fn parse_base_url(raw: &str) -> Result<Target, String> {
    match Url::parse(raw) {
        Ok(url) => Ok(jar::target(&url)),
        Err(ParseError::RelativeUrlWithoutBase) => {
            let first_segment = raw.split(['/', '?', '#']).next().unwrap_or_default();
            if first_segment.starts_with(':') {
                Err("missing protocol scheme".to_owned())
            } else if first_segment.contains(':') {
                Err("first path segment in URL cannot contain colon".to_owned())
            } else {
                Ok(Target::default())
            }
        }
        Err(err) => Err(err.to_string()),
    }
}

fn base_from_request<B>(req: &Request<B>) -> Option<Target> {
    let header = |name: &str| {
        req.headers()
            .get(name)
            .filter(|v| !v.is_empty())
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
    };

    let scheme = header(X_FORWARDED_PROTO).unwrap_or_else(|| "http".to_owned());

    // Go's `Request.Host` is the host of the request target, if it has one,
    // or the `Host` header.
    let mut host = header(X_FORWARDED_HOST)
        .or_else(|| req.uri().authority().map(|a| a.as_str().to_owned()))
        .or_else(|| header(HOST.as_str()))?;

    if let Some(port) = header(X_FORWARDED_PORT) {
        host = format!("{host}:{port}");
    }

    Some(Target::new(&scheme, &host, ""))
}

// The Go package has no tests.
#[cfg(test)]
mod tests {
    use http::HeaderMap;

    use super::*;

    fn cookies(all: bool, base_url: &str) -> Cookies {
        Cookies::new(Config {
            cookie_passthrough: true,
            cookie_passthrough_all: all,
            cookie_base_url: base_url.to_owned(),
        })
        .unwrap()
    }

    fn request(uri: &str, headers: &[(&str, &str)]) -> Request<()> {
        let mut builder = Request::builder().uri(uri).header("Cookie", "a=1; b=2");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(()).unwrap()
    }

    /// The `Cookie` header that `jar` gives for `url`.
    fn sent(jar: &CookieJar, url: &str) -> String {
        let mut headers = HeaderMap::new();
        jar.add_cookies(&url.parse().unwrap(), &mut headers);
        headers
            .get("Cookie")
            .map_or_else(String::new, |v| v.to_str().unwrap().to_owned())
    }

    #[test]
    fn passthrough_disabled() {
        let cookies = Cookies::new(Config::default()).unwrap();
        assert!(cookies.jar_from_request(&request("/", &[])).is_none());
    }

    #[test]
    fn passthrough_all_ignores_domains() {
        let jar = cookies(true, "")
            .jar_from_request(&request("/", &[]))
            .unwrap();
        assert_eq!(sent(&jar, "https://any.example/x"), "a=1; b=2");
        assert_eq!(sent(&jar, "https://other.example/"), "a=1; b=2");
    }

    #[test]
    fn base_url_from_config() {
        let jar = cookies(false, "http://ex.com/img/")
            .jar_from_request(&request("/", &[("Host", "proxy.com")]))
            .unwrap();
        assert_eq!(sent(&jar, "http://ex.com/img/a.jpg"), "a=1; b=2");
        assert_eq!(sent(&jar, "https://ex.com:8443/img/a.jpg"), "a=1; b=2");
        assert_eq!(sent(&jar, "http://ex.com/a.jpg"), "");
        assert_eq!(sent(&jar, "http://img.ex.com/img/a.jpg"), "");
        assert_eq!(sent(&jar, "http://proxy.com/img/a.jpg"), "");
    }

    #[test]
    fn base_url_from_request() {
        const HOST: (&str, &str) = ("Host", "a.com");
        const FORWARDED_HOST: (&str, &str) = ("X-Forwarded-Host", "b.com");

        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, bool);
        let cases: &[Case<'_>] = &[
            ("/", &[("Host", "a.com:8080")], "http://a.com/", true),
            ("http://a.com/", &[], "http://a.com/", true),
            ("/", &[], "http://a.com/", false),
            ("/", &[HOST, FORWARDED_HOST], "http://b.com/", true),
            ("/", &[HOST, FORWARDED_HOST], "http://a.com/", false),
            (
                "/",
                &[HOST, ("X-Forwarded-Port", "81")],
                "http://a.com/",
                true,
            ),
            (
                "/",
                &[HOST, ("X-Forwarded-Proto", "https")],
                "http://a.com/",
                true,
            ),
            // Go cannot split the host and the port, so it stores nothing.
            (
                "/",
                &[HOST, ("X-Forwarded-Port", "80]")],
                "http://a.com/",
                false,
            ),
            // The jar compares schemes exactly.
            (
                "/",
                &[HOST, ("X-Forwarded-Proto", "HTTPS")],
                "https://a.com/",
                false,
            ),
        ];
        for (uri, headers, url, expected) in cases {
            let jar = cookies(false, "")
                .jar_from_request(&request(uri, headers))
                .unwrap();
            assert_eq!(
                !sent(&jar, url).is_empty(),
                *expected,
                "{uri} {headers:?} {url}"
            );
        }
    }

    #[test]
    fn fetcher_jar() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CookieJar>();

        let jar = |all, base_url| {
            let mut req = request("/", &[]);
            req.headers_mut()
                .insert("Cookie", "a=1; b=\"q\"; c=x,y".parse().unwrap());
            cookies(all, base_url).jar_from_request(&req).unwrap()
        };
        let pairs = |jar: &CookieJar, url: &str| {
            let jar: &dyn imgproxy_fetcher::CookieJar = jar;
            jar.cookies(&imgproxy_fetcher::Url::parse(url).unwrap())
        };
        const ALL: &[&str] = &["a=1", "b=\"q\"", "c=\"x,y\""];
        const NONE: &[&str] = &[];

        for (base_url, url, expected) in [
            ("http://ex.com/img/", "https://ex.com:8443/img/a.jpg", ALL),
            ("http://ex.com/img/", "http://ex.com/a.jpg", NONE),
            ("http://ex.com/img/", "http://other.com/img/a.jpg", NONE),
            ("http://ex.com/img/", "s3://ex.com/img/a.jpg", NONE),
            // Go keeps the dot segments of the path.
            ("http://ex.com/img/", "http://ex.com/img/../a.jpg", ALL),
            ("http://ex.com/%FF/", "http://ex.com/%FF/a.jpg", ALL),
            ("http://ex.com/%FF/", "http://ex.com/%FE/a.jpg", NONE),
        ] {
            assert_eq!(pairs(&jar(false, base_url), url), expected, "{url}");
        }

        assert_eq!(pairs(&jar(true, ""), "s3://bucket/a.jpg"), ALL);
    }

    /// The accepted and rejected values come from Go's `url.Parse`.
    #[test]
    fn base_url_parsing() {
        let parse = |raw: &str| {
            Cookies::new(Config {
                cookie_base_url: raw.to_owned(),
                ..Config::default()
            })
        };

        for raw in [
            "example.com",
            "localhost:8080",
            "/a:b",
            "a?b:c",
            "ex.com:80/a",
        ] {
            parse(raw).unwrap();
        }
        for (raw, msg) in [
            (
                "127.0.0.1:8080",
                "can't parse cookie base URL: parse \"127.0.0.1:8080\": first path segment in URL cannot contain colon",
            ),
            (
                "://x",
                "can't parse cookie base URL: parse \"://x\": missing protocol scheme",
            ),
        ] {
            assert_eq!(parse(raw).unwrap_err().to_string(), msg);
        }
        for raw in ["http://ex.com:bad", "http://a b/"] {
            assert!(parse(raw).is_err());
        }

        let jar = cookies(false, "example.com")
            .jar_from_request(&request("/", &[]))
            .unwrap();
        assert_eq!(sent(&jar, "http://example.com/"), "");
    }
}
