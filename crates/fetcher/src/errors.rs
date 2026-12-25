use std::error::Error as StdError;
use std::fmt;
use std::io::{self, ErrorKind};

use http::{HeaderMap, StatusCode};
use imgproxy_base::errctx::Error;
use imgproxy_fetcher_transport::generichttp::SourceAddressError;
use imgproxy_fetcher_transport::{
    ContextError, SCHEME_AZURE, SCHEME_GCS, SCHEME_LOCAL, SCHEME_S3, SCHEME_SWIFT, UrlError,
    error_chain,
};

const MSG_SOURCE_IS_UNREACHABLE: &str = "Source is unreachable";
const SCHEME_DOCS_URL: &str = "https://docs.imgproxy.net/configuration/options#";

macro_rules! text_errors {
    ($($name:ident)*) => {$(
        #[derive(Clone, Debug)]
        pub struct $name(String);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl StdError for $name {}
    )*};
}

/// Errors that wrap an [`Error`] and, unlike `errctx::Error::new`, hide its
/// context.
macro_rules! wrapped_errors {
    ($($name:ident)*) => {$(
        #[derive(Clone, Debug)]
        pub struct $name(Error);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl StdError for $name {
            fn source(&self) -> Option<&(dyn StdError + 'static)> {
                Some(self.0.inner())
            }
        }
    )*};
}

text_errors!(RequestSchemeError PartialResponseError ResponseStatusError TooManyRedirectsError);
wrapped_errors!(RequestError RequestCanceledError RequestTimeoutError);

#[derive(Clone, Debug)]
pub struct NotModifiedError {
    headers: HeaderMap,
}

impl NotModifiedError {
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
}

impl fmt::Display for NotModifiedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not modified")
    }
}

impl StdError for NotModifiedError {}

fn unreachable(err: impl StdError + Send + Sync + 'static, status_code: u16) -> Error {
    Error::new(err)
        .with_status_code(status_code)
        .with_public_message(MSG_SOURCE_IS_UNREACHABLE)
        .with_should_report(false)
}

pub(crate) fn new_request_error(err: Error) -> Error {
    unreachable(RequestError(err), 404)
}

fn scheme_env_var(scheme: &str) -> Option<&'static str> {
    Some(match scheme {
        SCHEME_LOCAL => "IMGPROXY_LOCAL_FILESYSTEM_ROOT",
        SCHEME_S3 => "IMGPROXY_USE_S3",
        SCHEME_GCS => "IMGPROXY_USE_GCS",
        SCHEME_AZURE => "IMGPROXY_USE_ABS",
        SCHEME_SWIFT => "IMGPROXY_USE_SWIFT",
        _ => return None,
    })
}

pub(crate) fn new_request_scheme_error(scheme: &str) -> Error {
    let msg = format!("unknown scheme: {scheme}");

    match scheme_env_var(scheme) {
        Some(env_var) => unreachable(
            RequestSchemeError(format!("{msg} (set {env_var} to enable)")),
            404,
        )
        .with_docs_url(format!("{SCHEME_DOCS_URL}{env_var}")),
        None => unreachable(RequestSchemeError(msg), 404),
    }
}

pub(crate) fn new_partial_response_error(msg: &str) -> Error {
    unreachable(PartialResponseError(msg.to_owned()), 404)
}

pub(crate) fn new_response_status_error(status: StatusCode, body: &str) -> Error {
    let status = status.as_u16();

    let msg = if body.is_empty() {
        format!("status: {status}")
    } else {
        format!("status: {status}; {body}")
    };

    let status_code = match status {
        400..500 => status,
        500.. => 502,
        _ => 404,
    };

    unreachable(ResponseStatusError(msg), status_code)
}

pub(crate) fn new_too_many_redirects_error(n: usize) -> Error {
    unreachable(
        TooManyRedirectsError(format!("stopped after {n} redirects")),
        404,
    )
}

fn new_request_canceled_error(err: Error) -> Error {
    unreachable(RequestCanceledError(err), 499).with_prefix("source request is cancelled")
}

fn new_request_timeout_error(err: Error) -> Error {
    unreachable(RequestTimeoutError(err), 504).with_prefix("source request timed out")
}

pub(crate) fn new_not_modified_error(headers: HeaderMap) -> Error {
    Error::new(NotModifiedError { headers })
        .with_status_code(304)
        .with_public_message("Not modified")
        .with_should_report(false)
}

/// Turns the error of a request or of the reading of its body into one of the
/// error types of this crate. An unknown error stays as it is.
///
/// As in Go, an error that is classified already gets wrapped again if its
/// cause is a done context: the prefix repeats, the context stays the same.
pub fn wrap_error(err: impl Into<Error>) -> Error {
    let err: Error = err.into();

    let find =
        |matches: fn(&(dyn StdError + 'static)) -> bool| error_chain(err.inner()).any(matches);
    let is_context_error = |expected: ContextError| {
        error_chain(err.inner()).any(|err| err.downcast_ref() == Some(&expected))
    };

    if is_context_error(ContextError::DeadlineExceeded) {
        return new_request_timeout_error(err);
    }
    if is_context_error(ContextError::Canceled) {
        return new_request_canceled_error(err);
    }
    if find(|err| has_io_kind(err, ErrorKind::UnexpectedEof)) {
        return Error::new(PartialResponseError("response is incomplete".to_owned()))
            .with_status_code(422)
            .with_public_message("Source response is incomplete")
            .with_should_report(false);
    }
    if let Some(src_err) =
        error_chain(err.inner()).find_map(|err| err.downcast_ref::<SourceAddressError>())
    {
        return src_err.clone().into_error();
    }

    // Go looks at the error itself here, not at the errors that it wraps.
    let is_url_error = err.is::<UrlError>();
    if (is_url_error || err.is::<io::Error>()) && find(|err| has_io_kind(err, ErrorKind::TimedOut))
    {
        return new_request_timeout_error(err);
    }
    if is_url_error {
        return new_request_error(err);
    }

    err
}

fn has_io_kind(err: &(dyn StdError + 'static), kind: ErrorKind) -> bool {
    err.downcast_ref::<io::Error>()
        .is_some_and(|err| err.kind() == kind)
}
