use std::error::Error as StdError;

use std::fmt;

use imgproxy_base::errctx::Error;
use imgproxy_storage::ContextError;

/// Why a request to Google failed.
#[derive(Debug)]
pub(crate) enum Failure {
    ObjectNotExist,
    /// Go repeats the request until the context is done.
    Temporary(Error),
    Permanent(Error),
}

impl Failure {
    pub(crate) fn text(message: impl Into<String>) -> Self {
        Self::Permanent(Error::text(message.into()))
    }

    pub(crate) fn with_prefix(self, prefix: &str) -> Self {
        match self {
            Self::ObjectNotExist => self,
            Self::Temporary(err) => Self::Temporary(err.with_prefix(prefix)),
            Self::Permanent(err) => Self::Permanent(err.with_prefix(prefix)),
        }
    }

    /// An answer with an error status.
    pub(crate) fn status(status: u16, message: String) -> Self {
        let err = Error::text(message);
        match status {
            408 | 429 | 500..600 => Self::Temporary(err),
            _ => Self::Permanent(err),
        }
    }
}

impl From<ContextError> for Failure {
    fn from(err: ContextError) -> Self {
        Self::Permanent(Error::new(err))
    }
}

/// The context ended while the client waited to repeat a request.
#[derive(Debug)]
pub(crate) struct RetryFailed {
    pub(crate) context: ContextError,
    pub(crate) last: Error,
}

impl fmt::Display for RetryFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "retry failed with {}; last error: {}",
            self.context, self.last
        )
    }
}

impl StdError for RetryFailed {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.context)
    }
}

impl From<reqwest::Error> for Failure {
    /// Go repeats a request after a lost or refused connection, also by the text
    /// of the error.
    fn from(err: reqwest::Error) -> Self {
        const TEMPORARY: [&str; 5] = [
            "connection refused",
            "connection reset",
            "broken pipe",
            "connection closed",
            "operation timed out",
        ];

        let is_temporary = err.is_timeout()
            || std::iter::successors(Some(&err as &dyn StdError), |&err| err.source()).any(|err| {
                let text = err.to_string().to_lowercase();
                TEMPORARY.iter().any(|part| text.contains(part))
            });

        let err = Error::new(err);
        if is_temporary {
            Self::Temporary(err)
        } else {
            Self::Permanent(err)
        }
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::ObjectNotExist => Self::text("storage: object doesn't exist"),
            Failure::Temporary(err) | Failure::Permanent(err) => err,
        }
    }
}
