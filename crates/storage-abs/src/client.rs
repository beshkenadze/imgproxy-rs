//! The part of `azblob` that downloads a blob.

use std::borrow::Cow;
use std::fmt;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use http::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER};
use http::{HeaderName, StatusCode};
use imgproxy_base::errctx::{Error, Result};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use reqwest::{Response, Url};
use serde::de::IgnoredAny;
use serde_json::Value;

use crate::credential::DefaultCredential;
use crate::shared_key::SharedKey;

const VERSION: HeaderValue = HeaderValue::from_static("2026-12-06");

/// Go `url.QueryEscape`, which here gives `%20` for a space.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Go `url.PathEscape`.
const PATH_SEGMENT: &AsciiSet = &QUERY
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

const MAX_ATTEMPTS: u32 = 4;
const RETRY_DELAY: Duration = Duration::from_millis(800);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
const RETRY_STATUSES: [u16; 6] = [408, 429, 500, 502, 503, 504];

pub(crate) enum Auth {
    SharedKey(SharedKey),
    Default(DefaultCredential),
}

pub(crate) struct Client {
    http: reqwest::Client,
    endpoint: Url,
    auth: Auth,
}

pub(crate) enum DownloadError {
    /// An answer with an error status, and its text in Go.
    Status(StatusCode, String),
    Other(Error),
}

impl<E: Into<Error>> From<E> for DownloadError {
    fn from(err: E) -> Self {
        Self::Other(err.into())
    }
}

impl Client {
    pub(crate) fn new(http: reqwest::Client, endpoint: &str, auth: Auth) -> Result<Self> {
        let mut url = Url::parse(endpoint)
            .map_err(|err| Error::text(format!("parse {endpoint:?}: {err}")))?;
        if url.cannot_be_a_base() {
            return Err(Error::text(format!("parse {endpoint:?}: not an HTTP URL")));
        }

        // Go sorts the parameters, for example of a SAS token.
        if url.query().is_some() {
            let mut params: Vec<_> = url.query_pairs().into_owned().collect();
            params.sort_by(|a, b| a.0.cmp(&b.0));
            let escape = |s| utf8_percent_encode(s, QUERY).to_string();
            let params: Vec<_> = params
                .iter()
                .map(|(name, value)| format!("{}={}", escape(name), escape(value)))
                .collect();
            url.set_query(Some(&params.join("&")));
        }

        Ok(Self {
            http,
            endpoint: url,
            auth,
        })
    }

    /// `None` stands for the answer `304`, which Go takes for an empty success.
    pub(crate) async fn download(
        &self,
        container: &str,
        blob: &str,
        range: Option<&str>,
    ) -> Result<Option<Response>, DownloadError> {
        let escape = |s| utf8_percent_encode(s, PATH_SEGMENT);

        let mut url = self.endpoint.clone();
        let base = url.path().trim_end_matches('/');
        // Go does not escape the container, but it fails for the characters that
        // the URL parser would remove here.
        let path = format!("{base}/{}/{}", escape(container), escape(blob));
        url.set_path(&path);

        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/octet-stream"));
        headers.insert("x-ms-version", VERSION);
        if let Some(range) = range {
            headers.insert("x-ms-range", HeaderValue::from_str(range)?);
        }

        let response = self.send(&url, headers).await?;
        match response.status() {
            StatusCode::OK | StatusCode::PARTIAL_CONTENT => Ok(Some(response)),
            StatusCode::NOT_MODIFIED => Ok(None),
            status => {
                let text = error_text(&url, response).await;
                Err(DownloadError::Status(status, text))
            }
        }
    }

    async fn send(&self, url: &Url, mut headers: HeaderMap) -> Result<Response> {
        let mut attempt = 1;

        loop {
            self.authorize(url, &mut headers).await?;
            let request = self.http.get(url.clone()).headers(headers.clone());
            let result = request.send().await;

            let is_final = match &result {
                Ok(response) => !RETRY_STATUSES.contains(&response.status().as_u16()),
                Err(_) => false,
            };
            if is_final || attempt == MAX_ATTEMPTS {
                return Ok(result?);
            }

            let delay = match result.as_ref().ok().and_then(retry_after) {
                Some(delay) if delay > MAX_RETRY_DELAY => return Ok(result?),
                Some(delay) => delay,
                None => {
                    let delay = RETRY_DELAY * ((1 << attempt) - 1);
                    let jitter = fastrand::f64() / 2.0 + 0.8;
                    delay.mul_f64(jitter).min(MAX_RETRY_DELAY)
                }
            };
            tokio::time::sleep(delay).await;
            attempt += 1;
        }
    }

    async fn authorize(&self, url: &Url, headers: &mut HeaderMap) -> Result<()> {
        let value = match &self.auth {
            Auth::SharedKey(key) => {
                let date = httpdate::fmt_http_date(SystemTime::now());
                headers.insert("x-ms-date", HeaderValue::from_str(&date)?);
                HeaderValue::from_str(&key.authorization(url, headers))?
            }
            Auth::Default(_) if url.scheme() != "https" => {
                return Err(Error::text(
                    "authorized requests are not permitted for non-TLS protected (https) endpoints",
                ));
            }
            Auth::Default(credential) => credential.authorization().await?,
        };
        headers.insert(AUTHORIZATION, value);

        Ok(())
    }
}

fn retry_after(response: &Response) -> Option<Duration> {
    const MILLISECONDS: [HeaderName; 2] = [
        HeaderName::from_static("retry-after-ms"),
        HeaderName::from_static("x-ms-retry-after-ms"),
    ];

    let get = |name| response.headers().get(name)?.to_str().ok();
    let number = |name| get(name)?.parse().ok().filter(|n: &u64| *n > 0);

    MILLISECONDS
        .iter()
        .find_map(|name| number(name).map(Duration::from_millis))
        .or_else(|| number(&RETRY_AFTER).map(Duration::from_secs))
        .or_else(|| {
            let date = httpdate::parse_http_date(get(&RETRY_AFTER)?).ok()?;
            date.duration_since(SystemTime::now()).ok()
        })
}

/// Go `azcore.ResponseError`. The text becomes the body of the answer.
async fn error_text(url: &Url, response: Response) -> String {
    const LINE: &str =
        "--------------------------------------------------------------------------------";

    struct Status(StatusCode, Option<hyper::ext::ReasonPhrase>);

    impl fmt::Display for Status {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let reason = match &self.1 {
                Some(reason) => String::from_utf8_lossy(reason.as_bytes()),
                None => self.0.canonical_reason().unwrap_or_default().into(),
            };
            write!(f, "{0}: {0} {reason}", self.0.as_u16())
        }
    }

    let status = Status(response.status(), response.extensions().get().cloned());
    let code = response
        .headers()
        .get("x-ms-error-code")
        .and_then(|code| code.to_str().ok())
        .map(str::to_owned);

    let (code, body) = match response.bytes().await {
        Ok(body) if body.is_empty() => (code, "Response contained no body".to_owned()),
        Ok(body) => {
            let code = code.or_else(|| error_code(&String::from_utf8_lossy(&body)));
            let body = indent_json(&body).map_or(Cow::Borrowed(&*body), Cow::Owned);
            (code, String::from_utf8_lossy(&body).into_owned())
        }
        Err(err) => (code, format!("Error reading response body: {err}")),
    };
    let code = match code {
        Some(code) => format!("ERROR CODE: {code}"),
        None => "ERROR CODE UNAVAILABLE".to_owned(),
    };

    let origin = url.origin().ascii_serialization();
    format!(
        "GET {origin}{}\n{LINE}\nRESPONSE {status}\n{code}\n{LINE}\n{body}\n{LINE}\n",
        url.path()
    )
}

/// Go `json.Indent`. Changes only the space between the tokens. Returns `None`
/// for a body that Go prints as it is.
fn indent_json(body: &[u8]) -> Option<Vec<u8>> {
    const MAX_DEPTH: usize = 32;

    serde_json::from_slice::<IgnoredAny>(body).ok()?;

    fn new_line(out: &mut Vec<u8>, depth: usize) {
        out.push(b'\n');
        out.resize(out.len() + 2 * depth, b' ');
    }

    let mut out = Vec::with_capacity(body.len() * 2);
    let mut depth = 0;
    let mut is_open = false;
    let mut in_string = false;
    let mut is_escaped = false;

    for &byte in body {
        if in_string {
            out.push(byte);
            match byte {
                _ if is_escaped => is_escaped = false,
                b'\\' => is_escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }

        if byte.is_ascii_whitespace() {
            // Go keeps the space after the document.
            if depth == 0 && !out.is_empty() {
                out.push(byte);
            }
            continue;
        }

        let is_close = matches!(byte, b'}' | b']');
        if is_open && !is_close {
            new_line(&mut out, depth);
        }

        match byte {
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
                out.push(byte);
            }
            b'}' | b']' => {
                depth -= 1;
                if !is_open {
                    new_line(&mut out, depth);
                }
                out.push(byte);
            }
            b',' => {
                out.push(byte);
                new_line(&mut out, depth);
            }
            b':' => out.extend(b": "),
            _ => {
                in_string = byte == b'"';
                out.push(byte);
            }
        }
        is_open = matches!(byte, b'{' | b'[');
    }

    Some(out)
}

fn error_code(body: &str) -> Option<String> {
    static XML: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"<(?:\w+:)?[c|C]ode>\s*(\w+)\s*</(?:\w+:)?[c|C]ode>").expect("valid regex")
    });

    if let Ok(Value::Object(json)) = serde_json::from_str(body) {
        let inner = json.get("error").or_else(|| json.get("odata.error"));
        let code = match inner {
            Some(inner) => inner.get("code"),
            None => json.get("code"),
        };
        if let Some(Value::String(code)) = code {
            return Some(code.clone());
        }
    }

    XML.captures(body).map(|captures| captures[1].to_owned())
}
