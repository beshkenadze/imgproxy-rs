use async_trait::async_trait;
use http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap,
    HeaderValue, LAST_MODIFIED, RANGE,
};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_storage::{Context, ObjectReader, Reader, common};

use crate::Storage;
use crate::client::Object;
use crate::error::Failure;

#[async_trait]
impl Reader for Storage {
    async fn get_object(
        &self,
        ctx: &Context,
        req_header: &HeaderMap,
        bucket: &str,
        key: &str,
        query: &str,
    ) -> Result<ObjectReader> {
        if bucket.is_empty() || key.is_empty() {
            return Ok(ObjectReader::not_found(
                "invalid GCS Storage URL: bucket name or object key are empty",
            ));
        }

        if !common::is_bucket_allowed(
            bucket,
            &self.config.allowed_buckets,
            &self.config.denied_buckets,
        ) {
            return Err(Error::text(format!(
                "access to the GCS bucket {bucket} is denied"
            )));
        }

        // The HTTP client would resolve such a segment. A dot segment in the key
        // is safe: its slashes are escaped.
        if matches!(bucket, "." | "..") {
            return Ok(ObjectReader::not_found(
                "invalid GCS Storage URL: the path has a dot segment",
            ));
        }

        let generation = query.parse().ok().filter(|generation| *generation > 0);

        if let Some(range) = req_header.get(RANGE).filter(|range| !range.is_empty()) {
            let Ok((start, end)) = imgproxy_httprange::parse(range.to_str()?) else {
                return Ok(ObjectReader::invalid_range());
            };

            if end != 0 {
                let length = if end < 0 {
                    -1
                } else {
                    // Negative for the largest range, which means to the end.
                    end.wrapping_sub(start).wrapping_add(1)
                };
                let object = self
                    .client
                    .read(ctx, bucket, key, generation, start, length)
                    .await
                    .map_err(Error::from)?;
                return partial_content(object, end);
            }
        }

        let object = match self.client.read(ctx, bucket, key, generation, 0, -1).await {
            Ok(object) => object,
            Err(err @ Failure::ObjectNotExist) => {
                return Ok(ObjectReader::not_found(Error::from(err).to_string()));
            }
            Err(err) => return Err(err.into()),
        };

        let mut header = HeaderMap::new();
        header.insert(ETAG, etag(&object)?);
        header.insert(LAST_MODIFIED, object.last_modified.clone());

        if common::is_not_modified(req_header, &header) {
            return Ok(ObjectReader::not_modified(&header));
        }

        set_headers(&mut header, &object, object.size);

        Ok(ObjectReader::ok(header, object.body))
    }
}

fn partial_content(object: Object, mut end: i64) -> Result<ObjectReader> {
    if end < 0 || end >= object.size {
        end = object.size.wrapping_sub(1);
    }

    let range = format!("bytes {}-{end}/{}", object.start_offset, object.size);

    let mut header = HeaderMap::new();
    header.insert(CONTENT_RANGE, HeaderValue::from_str(&range)?);
    let length = end.wrapping_sub(object.start_offset).wrapping_add(1);
    set_headers(&mut header, &object, length);

    Ok(ObjectReader::partial_content(header, object.body))
}

/// Made from the checksum and the time of the last change.
fn etag(object: &Object) -> Result<HeaderValue> {
    let etag: String = object
        .crc
        .to_le_bytes()
        .into_iter()
        .chain(object.last_modified_nanos.to_le_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect();

    Ok(HeaderValue::from_str(&etag)?)
}

fn set_headers(header: &mut HeaderMap, object: &Object, size: i64) {
    header.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    header.insert(CONTENT_LENGTH, size.into());
    header.insert(CONTENT_TYPE, object.content_type.clone());
    header.insert(CACHE_CONTROL, object.cache_control.clone());
}
