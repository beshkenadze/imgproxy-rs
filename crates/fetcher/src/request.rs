use std::sync::LazyLock;
use std::time::Duration;

use async_compression::tokio::bufread::GzipDecoder;
use http::header::{
    CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderName,
};
use http::{Response, StatusCode};
use imgproxy_base::errctx::Result;
use imgproxy_fetcher_transport::{self as transport, Body, Url, is_url_scheme_http};
use regex::Regex;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use crate::client::Client;
use crate::errors::{
    new_not_modified_error, new_partial_response_error, new_response_status_error,
};
use crate::{Fetcher, wrap_error};

/// The message of an error of a lost connection.
const CONNECTION_LOST_ERROR: &str = "client connection lost";
/// The delay before a request is sent again.
const BOUNCE_DELAY: Duration = Duration::from_micros(100);

/// Checks that a partial response has the entire image.
static CONTENT_RANGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^bytes ((?-u:\d+)-(?-u:\d+)|\*)/((?-u:\d+)|\*)$").expect("valid regex")
});

/// A request to a source. Dropping it does not cancel the reading of the
/// response, [`Request::cancel`] and dropping the response do. Only `cancel`
/// stops the download timeout before its time, so call it when the work is
/// over, as Go does.
pub struct Request {
    fetcher: Fetcher,
    request: transport::Request,
}

impl Request {
    pub(crate) fn new(fetcher: Fetcher, request: transport::Request) -> Self {
        Self { fetcher, request }
    }

    /// Sends the request and returns the response with any status.
    ///
    /// The extensions of the response have the final [`Url`], after the
    /// redirects (Go `res.Request.URL`).
    pub async fn send(&self) -> Result<Response<Body>> {
        let client = Client::new(
            &self.fetcher.transport,
            self.fetcher.config.max_redirects,
            is_url_scheme_http(&self.request.url),
        );

        loop {
            let err = match client.execute(&self.request).await {
                Ok(res) => return Ok(res),
                Err(err) => err,
            };

            if err.to_string().contains(CONNECTION_LOST_ERROR) {
                let delay = tokio::time::sleep(BOUNCE_DELAY);
                if self.request.ctx.run(delay).await.is_err() {
                    return Err(err);
                }
                continue;
            }

            return Err(wrap_error(err));
        }
    }

    /// Sends the request and returns the response with the entire image.
    ///
    /// Other than [`Request::send`], it turns a response without the image into
    /// an error and decompresses a gzip response.
    pub async fn fetch(&self) -> Result<Response<Body>> {
        let res = self.send().await?;

        match res.status() {
            StatusCode::OK => {}
            StatusCode::NOT_MODIFIED => {
                return Err(new_not_modified_error(res.into_parts().0.headers));
            }
            StatusCode::PARTIAL_CONTENT => check_partial_content(res.headers())?,
            status => {
                let body = read_error_body(res).await;
                return Err(new_response_status_error(status, &body));
            }
        }

        unwrap_gzip_body(res).await
    }

    /// Cancels the request and the reading of its response.
    pub fn cancel(&self) {
        self.request.ctx.cancel();
    }

    /// Go `defer req.Cancel()`: cancels the request when the guard is dropped.
    pub fn cancel_on_drop(&self) -> CancelOnDrop<'_> {
        CancelOnDrop(self)
    }

    /// The URL of the request, before any redirects.
    pub fn url(&self) -> &Url {
        &self.request.url
    }
}

/// See [`Request::cancel_on_drop`].
pub struct CancelOnDrop<'a>(&'a Request);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &HeaderName) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// Checks that a partial response has the entire image.
fn check_partial_content(headers: &HeaderMap) -> Result<()> {
    let Some(parts) = CONTENT_RANGE_RE.captures(header_str(headers, &CONTENT_RANGE)) else {
        return Err(new_partial_response_error(
            "Partial response with invalid Content-Range header",
        ));
    };

    let length = match &parts[2] {
        "*" => header_str(headers, &CONTENT_LENGTH),
        length => length,
    };
    let length: i64 = length.parse().unwrap_or_default();

    let is_complete = parts[1].split_once('-').is_some_and(|(start, end)| {
        start == "0" && length > 0 && end.parse().unwrap_or(0) == length - 1
    });

    if !is_complete {
        return Err(new_partial_response_error(
            "Partial response with incomplete content",
        ));
    }

    Ok(())
}

/// Returns the beginning of the body if it is a text.
async fn read_error_body(res: Response<Body>) -> String {
    if !header_str(res.headers(), &CONTENT_TYPE).starts_with("text/") {
        return String::new();
    }

    let mut body = Vec::new();
    // What was read before an error is good enough.
    let _ = res.into_body().take(1024).read_to_end(&mut body).await;
    String::from_utf8_lossy(&body).into_owned()
}

/// Decompresses the body. The transport does not ask for compression, because
/// images are usually compressed already, but some servers use it anyway.
async fn unwrap_gzip_body(res: Response<Body>) -> Result<Response<Body>> {
    if header_str(res.headers(), &CONTENT_ENCODING) != "gzip" {
        return Ok(res);
    }

    let (mut parts, body) = res.into_parts();

    let mut decoder = GzipDecoder::new(BufReader::new(body));
    decoder.multiple_members(true);
    let mut body = BufReader::new(decoder);
    // An invalid header is an error of the request, as in Go.
    body.fill_buf().await?;

    // `Content-Length` is the length of the compressed body.
    parts.headers.remove(CONTENT_ENCODING);
    parts.headers.remove(CONTENT_LENGTH);

    Ok(Response::from_parts(parts, Box::new(body)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn partial_content() {
        for (range, length, expected) in [
            ("bytes 0-9/10", "", None),
            ("bytes 0-9/*", "10", None),
            ("bytes 0-0/1", "", None),
            ("bytes 0-9/*", "", Some("incomplete content")),
            ("bytes 0-8/10", "", Some("incomplete content")),
            ("bytes 1-9/10", "", Some("incomplete content")),
            ("bytes */10", "", Some("incomplete content")),
            ("bytes 0-0/0", "", Some("incomplete content")),
            ("", "", Some("invalid Content-Range header")),
            ("bytes 0-9", "", Some("invalid Content-Range header")),
            ("0-9/10", "", Some("invalid Content-Range header")),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_RANGE, HeaderValue::from_static(range));
            headers.insert(CONTENT_LENGTH, HeaderValue::from_static(length));

            let err = check_partial_content(&headers).err();
            assert_eq!(
                err.as_ref().map(ToString::to_string),
                expected.map(|msg| format!("Partial response with {msg}")),
                "{range} {length}"
            );
            assert!(err.is_none_or(|err| err.status_code() == 404));
        }
    }
}
