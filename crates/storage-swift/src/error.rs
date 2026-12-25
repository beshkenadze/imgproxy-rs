use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;

use reqwest::Response;

/// Go reads so much of the body of an answer for the text of the error.
const BODY_LIMIT: usize = 1024;

#[derive(Debug)]
pub(crate) struct Error {
    /// Zero if there was no answer.
    pub(crate) status: u16,
    message: String,
    source: Option<reqwest::Error>,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source.as_ref().map(|err| err as _)
    }
}

impl From<reqwest::Error> for Error {
    fn from(err: reqwest::Error) -> Self {
        Self {
            status: 0,
            message: err.to_string(),
            source: Some(err),
        }
    }
}

impl Error {
    pub(crate) fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            source: None,
        }
    }

    pub(crate) fn timeout() -> Self {
        Self::new(408, "Timeout when reading or writing data")
    }
}

/// The texts that Go has for the statuses of a request.
#[derive(Clone, Copy)]
pub(crate) enum ErrorMap {
    Auth,
    Object,
}

impl ErrorMap {
    fn text(self, status: u16) -> Option<&'static str> {
        Some(match (status, self) {
            (400, _) => "Bad Request",
            (401, Self::Auth) => "Authorization Failed",
            (403, _) => "Operation forbidden",
            (304, Self::Object) => "Not Modified",
            (404, Self::Object) => "Object Not Found",
            (413, Self::Object) => "Too Large Object",
            (422, Self::Object) => "Object Corrupted",
            (429, Self::Object) => "TooManyRequests",
            (498, Self::Object) => "Rate Limit",
            _ => return None,
        })
    }

    /// Returns an error if the status is not a success.
    pub(crate) async fn check(self, response: Response) -> Result<Response, Error> {
        let status = response.status();

        let mut message = match self.text(status.as_u16()) {
            Some(text) => text.to_owned(),
            None if status.is_success() => return Ok(response),
            None => format!(
                "HTTP Error: {0}: {0} {1}",
                status.as_u16(),
                reason(&response)
            ),
        };

        if let Some(body) = long_body(response).await {
            message += &format!(": {body}");
        }

        Err(Error::new(status.as_u16(), message))
    }
}

/// The text of the status that the server sent.
fn reason(response: &Response) -> Cow<'_, str> {
    match response.extensions().get::<hyper::ext::ReasonPhrase>() {
        Some(reason) => String::from_utf8_lossy(reason.as_bytes()),
        None => response
            .status()
            .canonical_reason()
            .unwrap_or_default()
            .into(),
    }
}

/// The start of a body that is longer than the limit. Go ignores a shorter one,
/// because its reader reports the end together with the data.
async fn long_body(mut response: Response) -> Option<String> {
    let content_type = response.headers().get(http::header::CONTENT_TYPE)?;
    let content_type = content_type.to_str().ok()?.to_lowercase();
    if !["text", "json", "xml", "html", "plain"]
        .iter()
        .any(|part| content_type.contains(part))
    {
        return None;
    }

    let mut body = Vec::new();
    while body.len() <= BODY_LIMIT {
        body.extend_from_slice(&response.chunk().await.ok()??);
    }
    body.truncate(BODY_LIMIT);

    let body = String::from_utf8_lossy(&body).trim().to_owned();
    (!body.is_empty()).then_some(body)
}
