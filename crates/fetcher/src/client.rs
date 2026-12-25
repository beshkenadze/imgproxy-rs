//! Port of Go's `http.Client.Do` for GET requests. The redirects are followed
//! here and not in the HTTP library, because every hop has to go through
//! [`Transport`]: it verifies the address and can serve the hop from a storage.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http::header::{
    AUTHORIZATION, CONTENT_ENCODING, CONTENT_LANGUAGE, CONTENT_LOCATION, CONTENT_TYPE, COOKIE,
    HOST, HeaderMap, HeaderName, HeaderValue, LOCATION, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION,
    REFERER, WWW_AUTHENTICATE,
};
use http::{Response, StatusCode};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_cookiejar::{Cookie, Jar, Target, read_set_cookies};
use imgproxy_fetcher_transport::{Body, Request, RoundTripper, Transport, Url, UrlError};
use tokio::io::AsyncReadExt;

use crate::content_length;
use crate::errors::new_too_many_redirects_error;

/// The part of a redirect response that is read to keep the connection.
const MAX_BODY_SLURP_SIZE: i64 = 2 << 10;

pub(crate) struct Client<'a> {
    transport: &'a Transport,
    max_redirects: i64,
    /// Some servers set a cookie and redirect to check that it comes back.
    jar: Option<Jar>,
}

impl<'a> Client<'a> {
    pub(crate) fn new(transport: &'a Transport, max_redirects: i64, with_cookies: bool) -> Self {
        Self {
            transport,
            max_redirects,
            jar: with_cookies.then(|| Jar::new(None)),
        }
    }

    /// Sends the request and follows the redirects. Every error is a
    /// [`UrlError`]. The response has the final [`Url`] in its extensions.
    pub(crate) async fn execute(&self, initial: &Request) -> Result<Response<Body>> {
        let mut initial_headers = InitialHeaders::new(initial, self.jar.is_some());
        let mut strip_sensitive_headers = false;
        let mut strip_body_headers = false;
        let mut requests_sent = 0;
        let mut req = initial.clone();

        loop {
            let mut res = self
                .send(&req)
                .await
                .map_err(|err| url_error(req.url.redacted(), err))?;
            requests_sent += 1;

            let location = match res.status() {
                StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND | StatusCode::SEE_OTHER => {
                    strip_body_headers = true;
                    header_text(res.headers(), &LOCATION)
                }
                StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT => {
                    header_text(res.headers(), &LOCATION)
                }
                _ => String::new(),
            };
            if location.is_empty() {
                res.extensions_mut().insert(req.url);
                return Ok(res);
            }

            let (url, is_relative) = req
                .url
                .join(&location)
                .and_then(|url| Ok((url, !Url::parse(&location)?.is_abs())))
                .map_err(|err| {
                    let err = Error::text(format!(
                        "failed to parse Location header {location:?}: {err}"
                    ));
                    url_error(req.url.redacted(), err)
                })?;

            if self.jar.is_some() {
                initial_headers.forget_cookies(res.headers());
            }
            if initial.url.host() != url.host() && !is_same_site(&initial.url, &url) {
                strip_sensitive_headers = true;
            }
            let mut headers = initial_headers.copy(strip_sensitive_headers, strip_body_headers);

            // A custom host is valid for a relative redirect only.
            if is_relative
                && let Some(host) = req.headers.get(HOST)
                && host != req.url.host()
            {
                headers.insert(HOST, host.clone());
            }
            if let Some(referer) = referer(&req.url, &url, &headers) {
                headers.insert(REFERER, referer);
            }

            let is_last = requests_sent as i64 >= self.max_redirects;

            if content_length(&res) <= MAX_BODY_SLURP_SIZE {
                let mut body = res.into_body().take(MAX_BODY_SLURP_SIZE as u64);
                // If this fails, the connection is not used again.
                let mut sink = tokio::io::sink();
                let _ = req.ctx.run(tokio::io::copy(&mut body, &mut sink)).await;
            }

            if is_last {
                return Err(url_error(
                    location,
                    new_too_many_redirects_error(requests_sent),
                ));
            }

            req.url = url;
            req.headers = headers;
        }
    }

    async fn send(&self, req: &Request) -> Result<Response<Body>> {
        let mut req = req.clone();
        let cookie_target = cookie_target(&req);

        if let Some(jar) = &self.jar {
            let cookies = jar.cookies(&cookie_target);
            add_cookies(
                &mut req.headers,
                cookies.iter().map(Cookie::to_pair).collect(),
            );
        }

        let has_authorization = req
            .headers
            .get(AUTHORIZATION)
            .is_some_and(|value| !value.is_empty());
        if let Some(user) = req.url.user().filter(|_| !has_authorization) {
            let password = user.password.as_deref().unwrap_or_default();
            let credentials = STANDARD.encode(format!("{}:{password}", user.username));
            let value = HeaderValue::try_from(format!("Basic {credentials}"))?;
            req.headers.insert(AUTHORIZATION, value);
        }

        let res = self.transport.round_trip(&req).await?;

        if let Some(jar) = &self.jar {
            jar.set_cookies(&cookie_target, read_set_cookies(res.headers()));
        }

        Ok(res)
    }
}

fn url_error(url: String, err: Error) -> Error {
    Error::new(UrlError {
        op: "Get",
        url,
        err,
    })
}

fn header_text(headers: &HeaderMap, name: &HeaderName) -> String {
    headers.get(name).map_or_else(String::new, |value| {
        String::from_utf8_lossy(value.as_bytes()).into_owned()
    })
}

/// The URL that the cookies belong to: a custom host counts.
fn cookie_target(req: &Request) -> Target {
    let custom_host = header_text(&req.headers, &HOST);
    let host = match custom_host.as_str() {
        "" => req.url.host(),
        host => host,
    };

    Target::new(req.url.scheme(), host, &req.url.escaped_path())
}

/// Appends `name=value` pairs to the `Cookie` header.
pub(crate) fn add_cookies(headers: &mut HeaderMap, cookies: Vec<String>) {
    if cookies.is_empty() {
        return;
    }

    let mut all = vec![header_text(headers, &COOKIE)];
    all.retain(|cookies| !cookies.is_empty());
    all.extend(cookies);

    // An invalid cookie cannot get here from an HTTP header.
    if let Ok(value) = HeaderValue::from_str(&all.join("; ")) {
        headers.insert(COOKIE, value);
    }
}

/// The headers of the first request, which are copied to the next ones.
struct InitialHeaders {
    headers: HeaderMap,
    /// The cookies of the first request as names and `name=value` pairs.
    cookies: Vec<(String, String)>,
}

impl InitialHeaders {
    fn new(req: &Request, with_cookies: bool) -> Self {
        let mut headers = req.headers.clone();
        headers.remove(HOST);

        let cookies = if with_cookies {
            header_text(&headers, &COOKIE)
                .split(';')
                .map(str::trim)
                .filter_map(|cookie| {
                    Some((cookie.split_once('=')?.0.to_owned(), cookie.to_owned()))
                })
                .collect()
        } else {
            Vec::new()
        };

        Self { headers, cookies }
    }

    /// Drops the cookies that a response sets anew: from now on they come from
    /// the jar.
    fn forget_cookies(&mut self, response_headers: &HeaderMap) {
        let count = self.cookies.len();
        for cookie in read_set_cookies(response_headers) {
            self.cookies.retain(|(name, _)| *name != cookie.name);
        }
        if self.cookies.len() == count {
            return;
        }

        let mut cookies: Vec<_> = self.cookies.iter().map(|(_, c)| c.clone()).collect();
        cookies.sort_unstable();
        self.headers.remove(COOKIE);
        add_cookies(&mut self.headers, cookies);
    }

    fn copy(&self, strip_sensitive_headers: bool, strip_body_headers: bool) -> HeaderMap {
        let mut headers = self.headers.clone();

        if strip_sensitive_headers {
            for name in [
                AUTHORIZATION,
                WWW_AUTHENTICATE,
                COOKIE,
                HeaderName::from_static("cookie2"),
                PROXY_AUTHORIZATION,
                PROXY_AUTHENTICATE,
            ] {
                headers.remove(name);
            }
        }
        if strip_body_headers {
            for name in [
                CONTENT_ENCODING,
                CONTENT_LANGUAGE,
                CONTENT_LOCATION,
                CONTENT_TYPE,
            ] {
                headers.remove(name);
            }
        }

        headers
    }
}

/// Reports whether `dest` has the host of `initial` or its subdomain, so that
/// it can get the credentials and the cookies too.
fn is_same_site(initial: &Url, dest: &Url) -> bool {
    let normalize = |url: &Url| {
        let host = url.hostname();
        if host.is_ascii() {
            return Some(host.to_ascii_lowercase());
        }
        url::Host::parse(host).ok().map(|host| host.to_string())
    };
    let (Some(parent), Some(sub)) = (normalize(initial), normalize(dest)) else {
        return false;
    };

    // An IPv6 address, possibly with a zone, has no subdomains.
    sub == parent
        || (!sub.contains([':', '%'])
            && sub
                .strip_suffix(&parent)
                .is_some_and(|prefix| prefix.ends_with('.')))
}

fn referer(last: &Url, new: &Url, headers: &HeaderMap) -> Option<HeaderValue> {
    if last.scheme() == "https" && new.scheme() == "http" {
        return None;
    }
    if headers.get(REFERER).is_some_and(|value| !value.is_empty()) {
        return None;
    }

    let mut referer = last.to_string();
    if let Some(user) = last.user() {
        referer = referer.replacen(&format!("{user}@"), "", 1);
    }

    HeaderValue::from_str(&referer).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_site() {
        for (initial, dest, expected) in [
            ("http://foo.com", "http://foo.com:81", true),
            ("http://foo.com", "https://FOO.com", true),
            ("http://foo.com", "http://sub.foo.com", true),
            ("http://sub.foo.com", "http://foo.com", false),
            ("http://foo.com", "http://barfoo.com", false),
            ("http://foo.com", "http://bar.com", false),
            (
                "http://www.example.com",
                "http://[::1%25.www.example.com]",
                false,
            ),
        ] {
            let parse = |url| Url::parse(url).unwrap();
            assert_eq!(
                is_same_site(&parse(initial), &parse(dest)),
                expected,
                "{initial} {dest}"
            );
        }
    }
}
