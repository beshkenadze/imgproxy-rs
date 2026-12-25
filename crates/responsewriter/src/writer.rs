use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue};
use imgproxy_httpheaders as httpheaders;

use crate::{Config, HttpResponseWriter, WriteError};

pub const CONTENT_SECURITY_POLICY: &str =
    "default-src 'none'; style-src 'unsafe-inline'; img-src data:; sandbox";

/// Used for `video/` and `audio/` responses.
pub const CONTENT_SECURITY_POLICY_MEDIA: &str =
    "default-src 'none'; media-src 'self'; sandbox allow-same-origin";

/// Go `math.MaxInt64` nanoseconds: the longest `time.Duration`.
const MAX_GO_DURATION_SECS: u64 = 9_223_372_036;

/// An HTTP response writer that also manages the response headers.
pub struct Writer {
    http: HttpResponseWriter,
    config: Arc<Config>,
    origin_headers: HeaderMap,
    /// Headers that go to the response right before it is written, unless the
    /// response has them already.
    result: HeaderMap,
    /// `max-age` of `Cache-Control`, negative if not set.
    max_age: i64,
    before_write_done: bool,
    observer: Option<Box<dyn Fn(u16) + Send + Sync>>,
}

impl Writer {
    pub(crate) fn new(config: Arc<Config>, http: HttpResponseWriter) -> Self {
        Self {
            http,
            config,
            origin_headers: HeaderMap::new(),
            result: HeaderMap::new(),
            max_age: -1,
            before_write_done: false,
            observer: None,
        }
    }

    /// Go `HTTPResponseWriter`.
    pub fn http_response_writer(&mut self) -> &mut HttpResponseWriter {
        &mut self.http
    }

    /// The headers of the response itself. They win over the ones that the
    /// other methods set.
    pub fn header(&mut self) -> &mut HeaderMap {
        self.http.header()
    }

    pub fn set_origin_headers(&mut self, h: HeaderMap) {
        self.origin_headers = h;
    }

    /// Limits the TTL because a fallback image is used, if a TTL for such
    /// images is configured.
    pub fn set_is_fallback_image(&mut self) {
        let ttl = self.config.fallback_image_ttl;
        if ttl <= 0 {
            return;
        }

        if self.max_age < 0 || self.max_age > ttl {
            self.max_age = ttl;
        }
    }

    /// Sets the TTL from a time; `None` is the Go zero time.
    pub fn set_expires(&mut self, expires: Option<SystemTime>) {
        let Some(expires) = expires else {
            return;
        };

        let until = expires.duration_since(SystemTime::now());
        let is_sooner = until.as_ref().map_or(true, |until| {
            *until < Duration::from_secs(self.max_age.max(0) as u64)
        });

        if self.max_age < 0 || is_sooner {
            let ttl = whole_secs(until.unwrap_or_default());
            self.max_age = self.config.default_ttl.min(ttl);
        }
    }

    /// See [`httpheaders::content_disposition_value`].
    pub fn set_content_disposition(
        &mut self,
        origin_url: &str,
        filename: &str,
        ext: &str,
        content_type: &str,
        return_attachment: bool,
    ) {
        let value = httpheaders::content_disposition_value(
            origin_url,
            filename,
            ext,
            content_type,
            return_attachment,
        );

        if !value.is_empty() {
            self.set_result(httpheaders::CONTENT_DISPOSITION, &value);
        }
    }

    /// Copies the named headers of the origin response.
    pub fn passthrough(&mut self, only: &[impl AsRef<str>]) {
        httpheaders::copy(&self.origin_headers, &mut self.result, only);
    }

    pub fn copy_from(&mut self, headers: &HeaderMap, only: &[impl AsRef<str>]) {
        httpheaders::copy(headers, &mut self.result, only);
    }

    /// Does nothing if the length is negative, which means unknown.
    pub fn set_content_length(&mut self, content_length: i64) {
        if content_length >= 0 {
            self.set_result(httpheaders::CONTENT_LENGTH, &content_length.to_string());
        }
    }

    pub fn set_content_type(&mut self, mime: &str) {
        self.set_result(httpheaders::CONTENT_TYPE, mime);
    }

    /// Sets the `Link` header with the canonical URL if it is enabled.
    pub fn set_canonical(&mut self, url: &str) {
        if !self.config.set_canonical_header {
            return;
        }

        if url.starts_with("https://") || url.starts_with("http://") {
            self.set_result(httpheaders::LINK, &format!("<{url}>; rel=\"canonical\""));
        }
    }

    /// `f` gets the status code of each `write_header`. As with the wrappers of
    /// Go, the 200 that the first `write` implies is not one of them.
    pub fn set_observer(&mut self, f: impl Fn(u16) + Send + Sync + 'static) {
        self.observer = Some(Box::new(f));
    }

    /// Writes the head of the response.
    pub fn write_header(&mut self, status_code: u16) {
        if let Some(observer) = &self.observer {
            observer(status_code);
        }
        self.before_write(status_code);
        self.http.write_header(status_code);
    }

    /// Writes a part of the body, and the head with the status 200 if it is
    /// not written yet.
    pub async fn write(&mut self, data: impl Into<Bytes>) -> Result<(), WriteError> {
        self.before_write(200);
        self.http.write(data).await
    }

    fn set_result(&mut self, name: &'static str, value: &str) {
        self.result.insert(name, header_value(value));
    }

    fn set_cache_control(&mut self, max_age: i64) -> bool {
        if max_age <= 0 {
            return false;
        }

        self.set_result(
            httpheaders::CACHE_CONTROL,
            &format!("max-age={max_age}, public"),
        );
        true
    }

    /// Takes `Cache-Control` from the origin response if that is enabled.
    fn set_cache_control_passthrough(&mut self) -> bool {
        if !self.config.cache_control_passthrough || self.max_age > 0 {
            return false;
        }

        if let Some(value) = self.origin_headers.get(httpheaders::CACHE_CONTROL)
            && !value.is_empty()
        {
            self.result
                .insert(httpheaders::CACHE_CONTROL, value.clone());
            return true;
        }

        let expires = self
            .origin_headers
            .get(httpheaders::EXPIRES)
            .and_then(|value| parse_expires(value.as_bytes()));

        expires.is_some_and(|expires| {
            let until = expires.duration_since(SystemTime::now());
            self.set_cache_control(whole_secs(until.unwrap_or_default()))
        })
    }

    /// Prevents script execution. Depends on `Content-Type`, so it runs last.
    fn set_csp(&mut self) {
        let is_media = self
            .result
            .get(httpheaders::CONTENT_TYPE)
            .is_some_and(|ct| {
                ct.as_bytes().starts_with(b"video/") || ct.as_bytes().starts_with(b"audio/")
            });

        self.set_result(
            httpheaders::CONTENT_SECURITY_POLICY,
            if is_media {
                CONTENT_SECURITY_POLICY_MEDIA
            } else {
                CONTENT_SECURITY_POLICY
            },
        );
    }

    fn flush_headers(&mut self, status_code: u16) {
        // An error response gets no Cache-Control unless a TTL was set, e.g.
        // for a fallback image: the client decides.
        if !self.set_cache_control(self.max_age)
            && status_code < 400
            && !self.set_cache_control_passthrough()
            && !self.set_cache_control(self.config.default_ttl)
        {
            self.set_result(httpheaders::CACHE_CONTROL, "no-cache");
        }

        self.set_csp();

        httpheaders::copy_all(&self.result, self.http.header(), false);
    }

    fn before_write(&mut self, status_code: u16) {
        if self.before_write_done {
            return;
        }
        self.before_write_done = true;

        let timeout = self.config.write_response_timeout.unsigned_abs();
        if let Some(deadline) = Instant::now().checked_add(timeout) {
            self.http.set_write_deadline(deadline);
        }

        self.flush_headers(status_code);
    }
}

fn whole_secs(d: Duration) -> i64 {
    d.as_secs().min(MAX_GO_DURATION_SECS) as i64
}

/// Go `time.Parse(http.TimeFormat, val)`: one layout, not the three of
/// `http.ParseTime`.
fn parse_expires(value: &[u8]) -> Option<SystemTime> {
    let (seconds, nanos) = imgproxy_httpheaders::parse_time_format(value)?;
    let since_epoch = Duration::new(seconds.unsigned_abs(), nanos);

    if seconds >= 0 {
        UNIX_EPOCH.checked_add(since_epoch)
    } else {
        UNIX_EPOCH.checked_sub(since_epoch)
    }
}

/// Go replaces line breaks in header values with spaces when it writes them;
/// `HeaderValue` accepts no control characters at all.
fn header_value(value: &str) -> HeaderValue {
    HeaderValue::from_bytes(value.as_bytes()).unwrap_or_else(|_| {
        let clean: Vec<u8> = value
            .bytes()
            .map(|b| if b.is_ascii_control() { b' ' } else { b })
            .collect();
        HeaderValue::from_bytes(&clean).unwrap_or(HeaderValue::from_static(""))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix_secs(value: &str) -> Option<u64> {
        let t = parse_expires(value.as_bytes())?;
        Some(t.duration_since(UNIX_EPOCH).unwrap().as_secs())
    }

    /// Go parses the origin `Expires` with `http.TimeFormat` alone.
    #[test]
    fn expires_has_one_layout() {
        assert_eq!(
            unix_secs("Sun, 01 Jan 2034 01:00:00 GMT"),
            Some(2_019_690_000)
        );
        // `time.Parse` takes a fraction of a second that the layout lacks.
        assert_eq!(
            unix_secs("Sun, 01 Jan 2034 01:00:00.500 GMT"),
            Some(2_019_690_000)
        );
        // The other layouts of `http.ParseTime`.
        assert_eq!(unix_secs("Sunday, 01-Jan-34 1:00:00 GMT"), None);
        assert_eq!(unix_secs("Sunday, 01-Jan-34 01:00:00 GMT"), None);
        assert_eq!(unix_secs("Sun Jan  1 01:00:00 2034"), None);
    }
}
