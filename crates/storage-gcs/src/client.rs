//! The part of `cloud.google.com/go/storage` that reads an object through the
//! XML API.

use std::io;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use crc_fast::{CrcAlgorithm, Digest};
use futures_util::stream;
use http::header::{
    CACHE_CONTROL, CONTENT_ENCODING, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, LAST_MODIFIED, RANGE,
};
use http::{HeaderValue, StatusCode};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_storage::{Body, Context};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use tokio_util::io::StreamReader;

use crate::auth::Auth;
use crate::error::{Failure, RetryFailed};

/// Go `url.PathEscape`.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const MAX_PAUSE: Duration = Duration::from_secs(30);

/// The nanoseconds of the zero Go time, which overflow, and its text.
const ZERO_TIME_NANOS: i64 = -6_795_364_578_871_345_152;
const ZERO_TIME_TEXT: HeaderValue = HeaderValue::from_static("Mon, 01 Jan 0001 00:00:00 GMT");

#[derive(Clone)]
pub(crate) struct Client {
    pub(crate) http: reqwest::Client,
    pub(crate) auth: Arc<Auth>,
    /// The scheme and the host: Go ignores the path of the endpoint.
    pub(crate) base_url: String,
}

/// An open object.
pub(crate) struct Object {
    pub(crate) size: i64,
    pub(crate) start_offset: i64,
    pub(crate) crc: u32,
    pub(crate) last_modified: HeaderValue,
    pub(crate) last_modified_nanos: i64,
    pub(crate) content_type: HeaderValue,
    pub(crate) cache_control: HeaderValue,
    pub(crate) body: Body,
}

/// Reads a part of an object, again from the place where a body broke.
struct Download {
    ctx: Context,
    client: Client,
    url: String,
    generation: Option<i64>,
    offset: i64,
    /// Negative means to the end.
    length: i64,
}

impl Client {
    pub(crate) async fn read(
        &self,
        ctx: &Context,
        bucket: &str,
        object: &str,
        generation: Option<i64>,
        offset: i64,
        length: i64,
    ) -> Result<Object, Failure> {
        if matches!(object, "." | "..") {
            return Err(Failure::text(format!(
                "storage: object name {object:?} is not valid"
            )));
        }

        let escape = |s| utf8_percent_encode(s, PATH_SEGMENT);
        let mut download = Download {
            ctx: ctx.clone(),
            client: self.clone(),
            url: format!("{}/{}/{}", self.base_url, escape(bucket), escape(object)),
            generation,
            offset,
            length,
        };

        let response = download.open(0).await?;
        parse_response(response, download)
    }
}

impl Download {
    /// Go `readerReopen`. Repeats the request until it succeeds or the context is
    /// done.
    async fn open(&mut self, seen: i64) -> Result<reqwest::Response, Failure> {
        let mut pause = FIRST_PAUSE;

        loop {
            let ctx = self.ctx.clone();
            match ctx.run(self.try_open(seen)).await? {
                Err(Failure::Temporary(last)) => {
                    tracing::debug!("GCS storage: repeating the request: {last}");
                    let sleep = tokio::time::sleep(pause.mul_f64(fastrand::f64()));
                    if let Err(context) = ctx.run(sleep).await {
                        let err = RetryFailed { context, last };
                        return Err(Failure::Permanent(Error::new(err)));
                    }
                    pause = (pause * 2).min(MAX_PAUSE);
                }
                res => return res,
            }
        }
    }

    async fn try_open(&mut self, seen: i64) -> Result<reqwest::Response, Failure> {
        let start = self.offset + seen;

        let url = match self.generation {
            Some(generation) => format!("{}?generation={generation}", self.url),
            None => self.url.clone(),
        };
        let auth = self.client.auth.headers().await;
        let auth = auth.map_err(|err| err.with_prefix(&format!("Get {url:?}")))?;

        let mut request = self.client.http.get(url).headers(auth);
        if self.length > 0 {
            // As in Go, the end of the largest range wraps twice.
            let end = self.offset.wrapping_add(self.length).wrapping_sub(1);
            request = request.header(RANGE, format!("bytes={start}-{end}"));
        } else if start > 0 {
            request = request.header(RANGE, format!("bytes={start}-"));
        }

        let response = request.send().await?;

        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Err(Failure::ObjectNotExist);
        }
        if !status.is_success() {
            let body = response.bytes().await.unwrap_or_default();
            let status = status.as_u16();
            return Err(Failure::status(
                status,
                format!(
                    "googleapi: got HTTP response code {status} with body: {}",
                    String::from_utf8_lossy(&body)
                ),
            ));
        }

        if start > 0 && status != StatusCode::PARTIAL_CONTENT && !is_gzip(response.headers()) {
            return Err(Failure::text("storage: partial request not satisfied"));
        }

        // The rest of the object must come from the same generation.
        if self.generation.is_none() {
            self.generation = parse_int(response.headers(), "x-goog-generation")?;
        }

        Ok(response)
    }
}

/// GCS sends the whole object, whatever the range is, if it is stored
/// compressed.
fn is_gzip(headers: &HeaderMap) -> bool {
    is_stored_as_gzip(headers) || header(headers, CONTENT_ENCODING.as_str()) == "gzip"
}

fn is_stored_as_gzip(headers: &HeaderMap) -> bool {
    header(headers, "x-goog-stored-content-encoding") == "gzip"
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

fn parse_int(headers: &HeaderMap, name: &str) -> Result<Option<i64>, Failure> {
    match header(headers, name) {
        "" => Ok(None),
        value => match value.parse() {
            Ok(value) => Ok(Some(value)),
            Err(_) => Err(Failure::text(invalid_int(value))),
        },
    }
}

fn invalid_int(value: &str) -> String {
    format!("strconv.ParseInt: parsing {value:?}: invalid syntax")
}

fn parse_response(response: reqwest::Response, download: Download) -> Result<Object, Failure> {
    let headers = response.headers();
    let is_partial = response.status() == StatusCode::PARTIAL_CONTENT;

    let (start_offset, size) = if is_partial {
        parse_content_range(header(headers, CONTENT_RANGE.as_str()).trim())?
    } else {
        let len = response.content_length();
        (0, len.map_or(-1, |len| len as i64))
    };

    let crc = parse_crc(headers);
    // The sum is of the stored bytes.
    let was_decompressed =
        is_stored_as_gzip(headers) && header(headers, CONTENT_ENCODING.as_str()) != "gzip";
    let expected_crc = crc.filter(|_| !is_partial && !was_decompressed);

    parse_int(headers, "x-goog-metageneration")?;

    let (last_modified, last_modified_nanos) = match header(headers, LAST_MODIFIED.as_str()) {
        "" => (ZERO_TIME_TEXT, ZERO_TIME_NANOS),
        value => {
            let time = httpdate::parse_http_date(value)
                .map_err(|_| Failure::text(format!("parsing time {value:?}")))?;
            let nanos = time.duration_since(UNIX_EPOCH).unwrap_or_default();
            let text = HeaderValue::from_str(&httpdate::fmt_http_date(time))
                .map_err(|err| Failure::Permanent(Error::new(err)))?;
            (text, nanos.as_nanos() as i64)
        }
    };

    let copy = |name| {
        let value: Option<&HeaderValue> = headers.get(name);
        value.cloned().unwrap_or(HeaderValue::from_static(""))
    };

    Ok(Object {
        size,
        start_offset,
        crc: crc.unwrap_or_default(),
        last_modified,
        last_modified_nanos,
        content_type: copy(CONTENT_TYPE),
        cache_control: copy(CACHE_CONTROL),
        body: read_body(response, download, expected_crc),
    })
}

/// Returns the offset of the first byte and the size of the whole object.
fn parse_content_range(value: &str) -> Result<(i64, i64), Failure> {
    let invalid =
        |reason: &str| Failure::text(format!("storage: invalid Content-Range {value:?}{reason}"));
    let parse = |s: &str| {
        s.parse::<i64>()
            .map_err(|_| invalid(&format!(": {}", invalid_int(s))))
    };

    let (range, size) = value
        .strip_prefix("bytes ")
        .and_then(|value| value.rsplit_once('/'))
        .ok_or_else(|| invalid(""))?;
    let size = parse(size)?;
    let start = match range.split_once('-') {
        Some((start, _)) => parse(start)?,
        None => 0,
    };

    Ok((start, size))
}

fn parse_crc(headers: &HeaderMap) -> Option<u32> {
    headers
        .get_all("x-goog-hash")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|value| value.strip_prefix("crc32c="))
        .find_map(|value| {
            let bytes = BASE64_STANDARD.decode(value).ok()?;
            Some(u32::from_be_bytes(bytes.try_into().ok()?))
        })
}

fn read_body(response: reqwest::Response, download: Download, expected_crc: Option<u32>) -> Body {
    struct State {
        response: reqwest::Response,
        download: Download,
        seen: i64,
        /// The bytes at the start of the response that were already read.
        skip: usize,
        digest: Digest,
    }

    let state = State {
        response,
        download,
        seen: 0,
        skip: 0,
        digest: Digest::new(CrcAlgorithm::Crc32Iscsi),
    };

    let chunks = stream::try_unfold(state, move |mut state| async move {
        loop {
            match state.response.chunk().await {
                Ok(Some(mut chunk)) => {
                    let skipped = chunk.split_to(state.skip.min(chunk.len()));
                    state.skip -= skipped.len();
                    state.seen += chunk.len() as i64;
                    state.digest.update(&chunk);
                    return Ok::<_, io::Error>(Some((chunk, state)));
                }
                Ok(None) => {
                    let got = state.digest.finalize() as u32;
                    return match expected_crc {
                        Some(want) if want != got => Err(io::Error::other(format!(
                            "storage: checksum mismatch: bad CRC on read: got {got}, want {want}"
                        ))),
                        _ => Ok(None),
                    };
                }
                Err(_) => {
                    state.response = state.download.open(state.seen).await.map_err(Error::from)?;
                    let is_partial = state.response.status() == StatusCode::PARTIAL_CONTENT;
                    state.skip = if is_partial { 0 } else { state.seen as usize };
                }
            }
        }
    });

    Box::new(StreamReader::new(Box::pin(chunks)))
}
