//! The transport of the Go SDK. The one of the SDK for Rust holds only 30
//! envelopes, and its `flush` can block without a limit.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use http::header::{CONTENT_TYPE, HeaderMap, RETRY_AFTER, USER_AGENT};
use http::{HeaderName, StatusCode};
use imgproxy_base::errctx::{Error, Result};
use sentry::{Envelope, Transport};

use crate::dsn::Dsn;
use crate::event;

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The Go SDK reads at most this much of an error, then sets the rate limit, and
/// then reads at most as much again. Of other answers it reads only the second part.
const MAX_RESPONSE_BYTES: usize = 16 << 10;

static X_SENTRY_AUTH: HeaderName = HeaderName::from_static("x-sentry-auth");

/// Keeps the envelopes that the client makes until the delivery sends them.
#[derive(Default)]
pub(crate) struct Outbox(Mutex<Vec<Envelope>>);

impl Outbox {
    pub(crate) fn take(&self) -> Vec<Envelope> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Transport for Outbox {
    fn send_envelope(&self, envelope: Envelope) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(envelope);
    }
}

pub(crate) struct Sender {
    http: reqwest::Client,
    url: String,
    auth: String,
    limited_until: Mutex<SystemTime>,
}

impl Sender {
    pub(crate) fn new(dsn: &Dsn) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(HTTP_TIMEOUT)
                .build()
                .map_err(Error::new)?,
            url: dsn.envelope_url(),
            auth: dsn.auth(event::USER_AGENT),
            limited_until: Mutex::new(SystemTime::UNIX_EPOCH),
        })
    }

    pub(crate) fn is_limited(&self) -> bool {
        let limit = self
            .limited_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *limit > SystemTime::now()
    }

    /// As in Go, an envelope that cannot be sent is lost without a message.
    pub(crate) async fn send(&self, envelope: Envelope) {
        let mut body = Vec::new();
        if envelope.to_writer(&mut body).is_err() {
            return;
        }

        let response = self
            .http
            .post(&self.url)
            .header(USER_AGENT, event::USER_AGENT)
            .header(CONTENT_TYPE, "application/x-sentry-envelope")
            .header(&X_SENTRY_AUTH, &self.auth)
            .body(body)
            .send()
            .await;

        let Ok(mut response) = response else { return };

        if response.status().is_client_error() || response.status().is_server_error() {
            drain(&mut response).await;
        }
        let until = rate_limit(response.status(), response.headers(), SystemTime::now());
        drain(&mut response).await;

        if let Some(until) = until {
            let mut limit = self
                .limited_until
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *limit = until.max(*limit);
        }
    }
}

async fn drain(response: &mut reqwest::Response) {
    let mut rest = MAX_RESPONSE_BYTES;
    while rest > 0
        && let Ok(Some(chunk)) = response.chunk().await
    {
        rest = rest.saturating_sub(chunk.len());
    }
}

/// Go `time.Duration(seconds) * time.Second`, which overflows without an error.
/// A negative duration is zero here: both end a limit at once.
fn go_seconds(seconds: i64) -> Duration {
    let nanos = seconds.wrapping_mul(1_000_000_000);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(0))
}

/// Until when Sentry takes no errors.
fn rate_limit(status: StatusCode, headers: &HeaderMap, now: SystemTime) -> Option<SystemTime> {
    let header = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty())
    };

    if let Some(limits) = header(HeaderName::from_static("x-sentry-rate-limits")) {
        return limits
            .split(',')
            .filter_map(|limit| {
                let mut parts = limit.trim().split(':');
                let seconds = parts.next()?.trim().parse::<f64>().ok()?;
                // No category stands for all of them.
                let applies = parts.next().unwrap_or_default().split(';').any(|category| {
                    let category = category.trim();
                    category.is_empty() || category.eq_ignore_ascii_case("error")
                });

                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a number that does not fit gives no limit in Go too"
                )]
                let seconds = seconds.max(0.0).ceil() as i64;
                applies.then(|| now + go_seconds(seconds))
            })
            .max();
    }

    (status == StatusCode::TOO_MANY_REQUESTS).then(|| {
        let retry_after = header(RETRY_AFTER);
        retry_after
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|seconds| *seconds >= 0)
            .map(|seconds| now + go_seconds(seconds))
            .or_else(|| httpdate::parse_http_date(retry_after?).ok())
            .unwrap_or(now + DEFAULT_RETRY_AFTER)
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn the_rate_limit_starts_after_the_error_is_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dsn = format!("http://key@{}/7", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 1024]).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 429 Limited\r\nRetry-After: 100\r\nContent-Length: 2\r\n\r\na",
                )
                .unwrap();
            thread::sleep(Duration::from_millis(500));
            let body_ends = SystemTime::now();
            stream.write_all(b"b").unwrap();
            // The request has to be read before the connection ends.
            let _ = stream.read_to_end(&mut Vec::new());
            body_ends
        });

        let sender = Sender::new(&Dsn::parse(&dsn).unwrap()).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(sender.send(sentry::protocol::Event::default().into()));
        let until = *sender.limited_until.lock().unwrap();
        drop(sender);

        assert!(until >= server.join().unwrap() + Duration::from_secs(100));
    }

    #[test]
    fn rate_limits() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let limit = |status: u16, name: &'static str, value: &'static str| {
            let headers = HeaderMap::from_iter([(
                HeaderName::from_static(name),
                http::HeaderValue::from_static(value),
            )]);
            rate_limit(StatusCode::from_u16(status).unwrap(), &headers, now)
                .map(|until| until.duration_since(now).unwrap().as_secs())
        };

        let limits = "x-sentry-rate-limits";
        assert_eq!(limit(200, limits, "10:error:key, 1.5:"), Some(10));
        assert_eq!(limit(200, limits, "5::organization"), Some(5));
        assert_eq!(limit(200, limits, "2700:transaction;session"), None);
        assert_eq!(limit(429, limits, "bad"), None);
        // These overflow in Go.
        assert_eq!(limit(200, limits, "10000000000:error"), Some(0));
        assert_eq!(limit(200, limits, "1e300:error"), Some(0));
        assert_eq!(limit(429, "retry-after", "10000000000"), Some(0));
        assert_eq!(limit(200, limits, "9223372036:error"), Some(9_223_372_036));
        assert_eq!(limit(429, "retry-after", "-1"), Some(60));

        assert_eq!(limit(429, "retry-after", "7"), Some(7));
        assert_eq!(
            limit(429, "retry-after", "Mon, 12 Jan 1970 13:46:50 GMT"),
            Some(10)
        );
        assert_eq!(limit(429, "retry-after", "bad"), Some(60));
        assert_eq!(limit(429, "other", ""), Some(60));
        assert_eq!(limit(500, "retry-after", "7"), None);
    }
}
