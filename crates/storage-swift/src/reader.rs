use std::io;

use async_trait::async_trait;
use futures_util::stream;
use http::header::{
    ETAG, HeaderMap, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH, RANGE, TRANSFER_ENCODING,
};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_storage::{Context, ObjectReader, Reader, common};
use reqwest::Response;
use tokio_util::io::StreamReader;

use crate::Storage;
use crate::error::{self, ErrorMap};

#[async_trait]
impl Reader for Storage {
    async fn get_object(
        &self,
        ctx: &Context,
        req_header: &HeaderMap,
        bucket: &str,
        name: &str,
        _query: &str,
    ) -> Result<ObjectReader> {
        if bucket.is_empty() || name.is_empty() {
            return Ok(ObjectReader::not_found(
                "invalid Swift URL: bucket name or object name are empty",
            ));
        }

        if !common::is_bucket_allowed(
            bucket,
            &self.config.allowed_buckets,
            &self.config.denied_buckets,
        ) {
            return Err(Error::text(format!(
                "access to the Swift bucket {bucket} is denied"
            )));
        }

        // The HTTP client would resolve such a segment and request another object.
        let is_dot = |segment: &str| matches!(segment, "." | "..");
        if bucket.split('/').chain(name.split('/')).any(is_dot) {
            return Ok(ObjectReader::not_found(
                "invalid Swift URL: the path has a dot segment",
            ));
        }

        let mut headers = HeaderMap::new();
        for name in [RANGE, IF_NONE_MATCH, IF_MODIFIED_SINCE] {
            if let Some(value) = req_header.get(&name).filter(|value| !value.is_empty()) {
                headers.insert(name, value.clone());
            }
        }
        let is_partial = headers.contains_key(RANGE);

        let request = async {
            let response = self.connection.get(bucket, name, &headers).await?;
            let header = convert_headers(response.headers());
            Ok((header, ErrorMap::Object.check(response).await))
        };
        let (header, response) = match ctx.run(request).await? {
            Ok((header, Ok(response))) => (header, response),
            Ok((header, Err(err))) if err.status == 304 => {
                return Ok(ObjectReader::not_modified(&header));
            }
            Ok((_, Err(err))) if err.status == 404 => {
                return Ok(ObjectReader::not_found(err.to_string()));
            }
            Ok((_, Err(err))) | Err(err) => {
                return Err(Error::new(err).with_prefix("error opening swift object"));
            }
        };

        if !is_partial && common::is_not_modified(req_header, &header) {
            return Ok(ObjectReader::not_modified(&header));
        }

        // Go answers 200 also to a request for a range.
        Ok(ObjectReader::ok(header, self.read_body(response)))
    }
}

impl Storage {
    /// Fails when no data comes for the timeout.
    fn read_body(&self, response: Response) -> imgproxy_storage::Body {
        let timeout = self.config.timeout.try_into().unwrap_or_default();

        let chunks = stream::try_unfold(response, move |mut response| async move {
            match tokio::time::timeout(timeout, response.chunk()).await {
                Ok(Ok(chunk)) => Ok(chunk.map(|chunk| (chunk, response))),
                Ok(Err(err)) => Err(io::Error::other(err)),
                Err(_) => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    error::Error::timeout(),
                )),
            }
        });

        Box::new(StreamReader::new(Box::pin(chunks)))
    }
}

/// The first value of every header.
fn convert_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for name in headers.keys() {
        // Not a header for Go.
        if name == TRANSFER_ENCODING {
            continue;
        }

        let value = &headers[name];
        let unquoted = value.to_str().ok().filter(|_| name == ETAG);
        let unquoted = unquoted.and_then(|tag| HeaderValue::from_str(tag.trim_matches('"')).ok());
        out.insert(name, unquoted.unwrap_or_else(|| value.clone()));
    }
    out
}
