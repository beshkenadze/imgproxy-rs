use std::error::Error as StdError;
use std::fmt;

use aws_sdk_s3::config::http::HttpResponse;
use aws_sdk_s3::error::{ProvideErrorMetadata, SdkError};
use http::StatusCode;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_storage::ObjectReader;

const RETRYABLE_STATUSES: [u16; 4] = [500, 502, 503, 504];
const RETRYABLE_CODES: [&str; 18] = [
    "BandwidthLimitExceeded",
    "EC2ThrottledException",
    "ExpiredToken",
    "InvalidToken",
    "LimitExceededException",
    "PriorRequestNotComplete",
    "ProvisionedThroughputExceededException",
    "RequestLimitExceeded",
    "RequestThrottled",
    "RequestThrottledException",
    "RequestTimeout",
    "RequestTimeoutException",
    "SlowDown",
    "Throttling",
    "ThrottlingException",
    "ThrottledException",
    "TooManyRequestsException",
    "TransactionInProgressException",
];

/// An error of an S3 or KMS call with the text of the Go SDK: the text can
/// become the body of the response.
#[derive(Debug)]
pub(crate) struct CallError {
    message: String,
    status: Option<u16>,
    bucket_region: Option<String>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for CallError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source.as_deref().map(|err| err as _)
    }
}

/// The service and the operation as Go names them.
pub(crate) struct Operation {
    pub(crate) name: &'static str,
    request_id: &'static str,
    has_host_id: bool,
    /// The error codes that have a type of their own in the SDK.
    modeled_codes: &'static [&'static str],
}

pub(crate) const GET_OBJECT: Operation = Operation {
    name: "S3: GetObject",
    request_id: "x-amz-request-id",
    has_host_id: true,
    // Go looks a code up among the errors of all the operations.
    modeled_codes: &[
        "AccessDenied",
        "AnnotationLimitExceeded",
        "AnnotationNameTooLong",
        "BucketAlreadyExists",
        "BucketAlreadyOwnedByYou",
        "EncryptionTypeMismatch",
        "IdempotencyParameterMismatch",
        "InvalidAnnotationName",
        "InvalidObjectState",
        "InvalidPrefix",
        "InvalidRequest",
        "InvalidWriteOffset",
        "NoSuchAnnotation",
        "NoSuchBucket",
        "NoSuchKey",
        "NoSuchPart",
        "NoSuchUpload",
        "NotFound",
        "ObjectAlreadyInActiveTierError",
        "ObjectNotInActiveTierError",
        "TooManyParts",
        "UnsupportedMediaType",
    ],
};

pub(crate) const DECRYPT: Operation = Operation {
    name: "KMS: Decrypt",
    request_id: "x-amzn-requestid",
    has_host_id: false,
    modeled_codes: &[
        "DependencyTimeoutException",
        "DisabledException",
        "DryRunOperationException",
        "IncorrectKeyException",
        "InvalidCiphertextException",
        "InvalidGrantTokenException",
        "InvalidKeyUsageException",
        "KMSInternalException",
        "KMSInvalidStateException",
        "KeyUnavailableException",
        "NotFoundException",
    ],
};

impl CallError {
    pub(crate) fn text(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            bucket_region: None,
            source: None,
        }
    }

    pub(crate) fn from_sdk<E>(
        operation: &Operation,
        err: SdkError<E, HttpResponse>,
        max_attempts: u32,
    ) -> Self
    where
        E: ProvideErrorMetadata + StdError + Send + Sync + 'static,
    {
        let prefix = format!("operation error {}, ", operation.name);

        let Some(response) = err.raw_response() else {
            return Self {
                message: prefix + &join_chain(&err),
                source: Some(Box::new(err)),
                ..Self::text("")
            };
        };

        let header = |name| response.headers().get(name).unwrap_or_default();
        let status = response.status().as_u16();

        let metadata = err.as_service_error().map(ProvideErrorMetadata::meta);
        let mut code = metadata.and_then(|m| m.code()).unwrap_or_default();
        let mut text = metadata.and_then(|m| m.message()).unwrap_or_default();

        let status_text;
        if code.is_empty() && text.is_empty() {
            text = StatusCode::from_u16(status)
                .ok()
                .and_then(|status| status.canonical_reason())
                .unwrap_or_default();
            status_text = text.replace(' ', "");
            code = &status_text;
        } else if code.is_empty() {
            code = "UnknownError";
        }

        let attempts = if RETRYABLE_STATUSES.contains(&status) || RETRYABLE_CODES.contains(&code) {
            format!("exceeded maximum number of attempts, {max_attempts}, ")
        } else {
            String::new()
        };
        let request_id = header(operation.request_id);
        let host_id = if operation.has_host_id {
            format!(", HostID: {}", header("x-amz-id-2"))
        } else {
            String::new()
        };
        let kind = if operation.modeled_codes.contains(&code) {
            ""
        } else {
            "api error "
        };

        Self {
            message: format!(
                "{prefix}{attempts}https response error StatusCode: {status}, \
                 RequestID: {request_id}{host_id}, {kind}{code}: {text}"
            ),
            status: Some(status),
            bucket_region: Some(header("x-amz-bucket-region").to_owned())
                .filter(|region| !region.is_empty()),
            source: Some(Box::new(err)),
        }
    }

    pub(crate) fn with_prefix(mut self, prefix: &str) -> Self {
        self.message.insert_str(0, prefix);
        self
    }

    /// The region of the bucket, if the request went to another one.
    pub(crate) fn correct_region(&self) -> Option<&str> {
        self.bucket_region
            .as_deref()
            .filter(|_| self.status == Some(301))
    }

    /// Go `handleError`.
    pub(crate) fn into_object(self) -> Result<ObjectReader> {
        match self.status.map(StatusCode::from_u16) {
            Some(Ok(status)) if status != StatusCode::MOVED_PERMANENTLY => {
                Ok(ObjectReader::error(status, self.message))
            }
            _ => Err(Error::new(self)),
        }
    }
}

fn join_chain(err: &(dyn StdError + 'static)) -> String {
    let mut messages: Vec<String> = std::iter::successors(Some(err), |&err| err.source())
        .map(ToString::to_string)
        .collect();
    messages.dedup();
    messages.join(": ")
}
