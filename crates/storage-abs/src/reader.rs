use std::io;

use async_trait::async_trait;
use futures_util::TryStreamExt;
use http::StatusCode;
use http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap,
    HeaderValue, LAST_MODIFIED, RANGE,
};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_storage::{Body, Context, ObjectReader, Reader, common};
use tokio_util::io::StreamReader;

use crate::Storage;
use crate::client::DownloadError;
use crate::container::is_valid_container_name;

#[async_trait]
impl Reader for Storage {
    async fn get_object(
        &self,
        ctx: &Context,
        req_header: &HeaderMap,
        container: &str,
        key: &str,
        _query: &str,
    ) -> Result<ObjectReader> {
        if container.is_empty() || key.is_empty() {
            return Ok(ObjectReader::not_found(
                "invalid Azure Storage URL: container name or object key are empty",
            ));
        }

        if !is_valid_container_name(container) {
            return Ok(ObjectReader::not_found(
                "invalid Azure Storage URL: invalid container name",
            ));
        }

        if !common::is_bucket_allowed(
            container,
            &self.config.allowed_buckets,
            &self.config.denied_buckets,
        ) {
            return Err(Error::text(format!(
                "access to the Azure Storage container {container} is denied"
            )));
        }

        // The HTTP client would resolve such a key. A dot segment inside the key is
        // safe: its slashes are escaped.
        if matches!(key, "." | "..") {
            return Ok(ObjectReader::not_found(
                "invalid Azure Storage URL: the path has a dot segment",
            ));
        }

        let Ok(range) = parse_range(req_header) else {
            return Ok(ObjectReader::invalid_range());
        };
        let is_partial = range.is_some();
        // Go does not send a range that is the whole object.
        let range = range.filter(|range| range != "bytes=0-");

        let response = match ctx
            .run(self.client.download(container, key, range.as_deref()))
            .await?
        {
            Ok(response) => response,
            Err(DownloadError::Status(status, text)) if status != StatusCode::MOVED_PERMANENTLY => {
                return Ok(ObjectReader::error(status, text));
            }
            Err(DownloadError::Status(_, text)) => return Err(Error::text(text)),
            Err(DownloadError::Other(err)) => return Err(err),
        };

        let mut header = HeaderMap::new();
        let mut body: Body = Box::new(tokio::io::empty());

        if let Some(response) = response {
            if let Some(etag) = response.headers().get(ETAG) {
                header.insert(ETAG, etag.clone());
            }
            if let Some(date) = response.headers().get(LAST_MODIFIED) {
                let date = date.to_str()?;
                let date = httpdate::parse_http_date(date)
                    .map_err(|_| Error::text(format!("parsing time {date:?}")))?;
                let date = HeaderValue::from_str(&httpdate::fmt_http_date(date))?;
                header.insert(LAST_MODIFIED, date);
            }

            if !is_partial && common::is_not_modified(req_header, &header) {
                return Ok(ObjectReader::not_modified(&header));
            }

            for name in [CONTENT_LENGTH, CONTENT_TYPE, CONTENT_RANGE, CACHE_CONTROL] {
                if let Some(value) = response.headers().get(&name) {
                    header.insert(name, value.clone());
                }
            }

            let chunks = response.bytes_stream().map_err(io::Error::other);
            body = Box::new(StreamReader::new(Box::pin(chunks)));
        }

        header.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));

        Ok(if is_partial {
            ObjectReader::partial_content(header, body)
        } else {
            ObjectReader::ok(header, body)
        })
    }
}

fn parse_range(req_header: &HeaderMap) -> Result<Option<String>> {
    let Some(range) = req_header.get(RANGE).filter(|range| !range.is_empty()) else {
        return Ok(None);
    };

    Ok(match imgproxy_httprange::parse(range.to_str()?)? {
        (_, 0) => None,
        (start, end) if end < 0 => Some(format!("bytes={start}-")),
        (start, end) => Some(format!("bytes={start}-{end}")),
    })
}
