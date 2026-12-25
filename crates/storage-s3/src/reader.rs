use async_trait::async_trait;
use aws_sdk_s3::operation::get_object::GetObjectOutput;
use aws_smithy_types::DateTime;
use aws_smithy_types::date_time::Format;
use http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE,
    ETAG, EXPIRES, HeaderMap, HeaderName, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH,
    LAST_MODIFIED, RANGE,
};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_httpheaders::X_AMZ_META_ECL;
use imgproxy_storage::{Body, Context, ObjectReader, Reader, common};

use crate::decrypt::attempts;
use crate::error::{CallError, GET_OBJECT};
use crate::{Client, Storage};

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
                "invalid S3 Storage URL: bucket name or object key are empty",
            ));
        }

        if !common::is_bucket_allowed(
            bucket,
            &self.config.allowed_buckets,
            &self.config.denied_buckets,
        ) {
            return Err(Error::text(format!(
                "access to the S3 bucket {bucket} is denied"
            )));
        }

        // The HTTP client would resolve such a segment and request another object.
        let is_dot = |segment: &str| matches!(segment, "." | "..");
        if is_dot(bucket) || key.split('/').any(is_dot) {
            return Ok(ObjectReader::not_found(
                "invalid S3 Storage URL: the path has a dot segment",
            ));
        }

        let bucket = match self.config.access_points.get(bucket) {
            Some(arn) if !arn.is_empty() => arn,
            _ => bucket,
        };

        let fetched = ctx
            .run(async {
                let client = self.bucket_client(bucket);
                let res = fetch(&client, req_header, bucket, key, query).await;

                // Repeat the call if the bucket is in another region.
                match res.as_ref().err().and_then(CallError::correct_region) {
                    Some(region) => {
                        let client = self.create_bucket_client(bucket, region);
                        fetch(&client, req_header, bucket, key, query).await
                    }
                    None => res,
                }
            })
            .await?;

        match fetched {
            Ok(fetched) => self.convert(fetched),
            Err(err) => err.into_object(),
        }
    }
}

/// An object and, if it is encrypted, its decrypted body.
struct Fetched {
    object: GetObjectOutput,
    decrypted: Option<Body>,
}

async fn fetch(
    client: &Client,
    req_header: &HeaderMap,
    bucket: &str,
    key: &str,
    query: &str,
) -> Result<Fetched, CallError> {
    let get = |name: HeaderName| {
        let value = req_header.get(name)?.to_str().ok()?;
        (!value.is_empty()).then(|| value.to_owned())
    };

    let mut request = client.s3.get_object().bucket(bucket).key(key);
    if !query.is_empty() {
        request = request.version_id(query);
    }

    if let Some(range) = get(RANGE) {
        request = request.range(range);
    } else {
        let date = get(IF_MODIFIED_SINCE)
            .and_then(|date| DateTime::from_str(&date, Format::HttpDate).ok());
        request = request
            .set_if_none_match(get(IF_NONE_MATCH))
            .set_if_modified_since(date);
    }

    let mut object = request
        .send()
        .await
        .map_err(|err| CallError::from_sdk(&GET_OBJECT, err, attempts(&client.s3)))?;

    let decrypted = match &client.decryptor {
        Some(decryptor) => Some(decryptor.decrypt(bucket, key, &mut object).await?),
        None => None,
    };

    Ok(Fetched { object, decrypted })
}

impl Storage {
    fn convert(&self, Fetched { object, decrypted }: Fetched) -> Result<ObjectReader> {
        let mut content_length = object.content_length().unwrap_or(-1);
        // The SDKs, also the Go one, strip the prefix of the names in the
        // metadata, so this name is never there and the length of the encrypted
        // object stays.
        if self.config.decryption_client_enabled
            && let Some(length) = object.metadata().and_then(|m| m.get(X_AMZ_META_ECL))
        {
            content_length = length.parse()?;
        }

        let last_modified = object
            .last_modified()
            .and_then(|date| date.fmt(Format::HttpDate).ok());

        let mut header = HeaderMap::new();
        if content_length > 0 {
            header.insert(CONTENT_LENGTH, content_length.into());
        }
        for (name, value) in [
            (CONTENT_TYPE, object.content_type()),
            (CONTENT_ENCODING, object.content_encoding()),
            (CACHE_CONTROL, object.cache_control()),
            (EXPIRES, object.expires_string()),
            (ETAG, object.e_tag()),
            (LAST_MODIFIED, last_modified.as_deref()),
            (ACCEPT_RANGES, object.accept_ranges()),
            (CONTENT_RANGE, object.content_range()),
        ] {
            if let Some(value) = value {
                header.insert(name, HeaderValue::from_bytes(value.as_bytes())?);
            }
        }

        let is_partial = object.content_range().is_some();
        let body =
            decrypted.unwrap_or_else(|| Box::new(Box::pin(object.body.into_async_read())) as Body);

        Ok(if is_partial {
            ObjectReader::partial_content(header, body)
        } else {
            ObjectReader::ok(header, body)
        })
    }
}
