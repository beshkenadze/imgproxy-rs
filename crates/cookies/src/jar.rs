//! The jars for the cookies of the user request: the one of Go's
//! `net/http/cookiejar` with the public suffix list, and the one of the Go
//! `cookies` package that gives every cookie to every URL.

use std::sync::{Mutex, MutexGuard, PoisonError};

use http::header::COOKIE;
use http::{HeaderMap, HeaderValue};
use imgproxy_cookiejar::{Cookie, Jar, Target, read_set_cookies};
use url::{Position, Url};

#[derive(Debug)]
pub struct CookieJar(Kind);

#[derive(Debug)]
enum Kind {
    Standard(Jar),
    PassthroughAll(Mutex<Vec<Cookie>>),
}

impl CookieJar {
    pub(crate) fn standard() -> Self {
        Self(Kind::Standard(Jar::new(Some(psl::suffix_str))))
    }

    pub(crate) fn passthrough_all() -> Self {
        Self(Kind::PassthroughAll(Mutex::default()))
    }

    /// Go `CookieJar.SetCookies`.
    pub fn set_cookies(&self, url: &Url, cookies: Vec<Cookie>) {
        self.set_cookies_for(&target(url), cookies);
    }

    /// Go `CookieJar.Cookies`: the cookies to send to `url`.
    pub fn cookies(&self, url: &Url) -> Vec<Cookie> {
        self.cookies_for(&target(url))
    }

    fn cookies_for(&self, target: &Target) -> Vec<Cookie> {
        match &self.0 {
            Kind::Standard(jar) => jar.cookies(target),
            Kind::PassthroughAll(cookies) => lock(cookies).clone(),
        }
    }

    /// Adds the cookies for `url` to the headers of a request, after the ones
    /// that are already there, like `http.Client` before each request.
    pub fn add_cookies(&self, url: &Url, headers: &mut HeaderMap) {
        let pairs = to_pairs(&self.cookies(url));
        if pairs.is_empty() {
            return;
        }

        let mut value = pairs.join("; ").into_bytes();
        if let Some(existing) = headers.get(COOKIE).filter(|v| !v.is_empty()) {
            value = [existing.as_bytes(), b"; ", &value].concat();
        }

        if let Ok(value) = HeaderValue::from_bytes(&value) {
            headers.insert(COOKIE, value);
        }
    }

    /// Stores the `Set-Cookie` headers of a response from `url`, like
    /// `http.Client` after each response.
    pub fn store_cookies(&self, url: &Url, headers: &HeaderMap) {
        self.set_cookies(url, read_set_cookies(headers));
    }

    pub(crate) fn set_cookies_for(&self, target: &Target, cookies: Vec<Cookie>) {
        match &self.0 {
            Kind::Standard(jar) => jar.set_cookies(target, cookies),
            Kind::PassthroughAll(stored) => {
                lock(stored).extend(cookies.into_iter().map(|c| Cookie {
                    name: c.name,
                    value: c.value,
                    quoted: c.quoted,
                    ..Cookie::default()
                }));
            }
        }
    }
}

impl imgproxy_fetcher::CookieJar for CookieJar {
    fn cookies(&self, url: &imgproxy_fetcher::Url) -> Vec<String> {
        let target = Target::new(url.scheme(), url.host(), &url.escaped_path());
        to_pairs(&self.cookies_for(&target))
    }
}

pub(crate) fn target(url: &Url) -> Target {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    Target::new(url.scheme(), host, url.path())
}

fn to_pairs(cookies: &[Cookie]) -> Vec<String> {
    cookies.iter().map(Cookie::to_pair).collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use http::header::SET_COOKIE;

    use super::*;

    fn url(s: &str) -> Url {
        s.parse().unwrap()
    }

    fn set_cookie_headers(lines: &[&str]) -> HeaderMap {
        lines
            .iter()
            .map(|line| (SET_COOKIE, line.parse().unwrap()))
            .collect()
    }

    #[test]
    fn standard_jar_has_the_public_suffix_list() {
        for (domain, sent) in [("co.uk", 0), ("a.co.uk", 1)] {
            let jar = CookieJar::standard();
            jar.store_cookies(
                &url("http://www.a.co.uk/"),
                &set_cookie_headers(&[&format!("a=1; domain={domain}")]),
            );
            let cookies = jar.cookies(&url("http://www.a.co.uk/"));
            assert_eq!(cookies.len(), sent, "{domain}");
        }
    }

    #[test]
    fn cookies_order() {
        let jar = CookieJar::standard();
        jar.store_cookies(
            &url("http://ex.com/"),
            &set_cookie_headers(&[
                "n1=1; path=/",
                "n2=1; path=/b",
                "n3=1; path=/b/longer",
                "n4=1; path=/",
                "n1=2; path=/",
            ]),
        );

        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, "own=1".parse().unwrap());
        jar.add_cookies(&url("http://ex.com/b/longer/x"), &mut headers);
        assert_eq!(headers[COOKIE], "own=1; n3=1; n2=1; n1=2; n4=1");
    }

    #[test]
    fn passthrough_all_keeps_response_cookies() {
        let jar = CookieJar::passthrough_all();
        jar.store_cookies(
            &url("http://a.com/"),
            &set_cookie_headers(&["a=1; domain=a.com; max-age=0", "a=2"]),
        );

        let mut headers = HeaderMap::new();
        jar.add_cookies(&url("http://b.com/"), &mut headers);
        assert_eq!(headers[COOKIE], "a=1; a=2");
    }
}
