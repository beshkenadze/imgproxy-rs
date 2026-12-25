use std::error::Error as StdError;
use std::fmt;
use std::io::{self, ErrorKind};
use std::sync::Arc;

/// An error of the buffer. It is `Clone` because every reader gets the same
/// stored source error; `?` turns it into an `errctx::Error`.
#[derive(Clone, Debug)]
pub enum Error {
    /// The source failed. A source shorter than the expected length gives an
    /// error of kind [`ErrorKind::UnexpectedEof`].
    Source(Arc<io::Error>),
    /// The buffer was closed.
    Closed,
    NegativeOffset,
    NegativePosition,
}

impl Error {
    pub(crate) fn unexpected_eof() -> Self {
        io::Error::new(ErrorKind::UnexpectedEof, "unexpected EOF").into()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Source(err) => return err.fmt(f),
            Self::Closed => "asyncbuffer.AsyncBuffer.ReadAt: attempt to read on closed reader",
            Self::NegativeOffset => "asyncbuffer.AsyncBuffer.ReadAt: negative offset",
            Self::NegativePosition => "asyncbuffer.AsyncBuffer.ReadAt: negative position",
        })
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Source(err) => Some(&**err),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Source(Arc::new(err))
    }
}

/// Keeps the kind of a source error; [`io::Error::get_ref`] gives the [`Error`].
impl From<Error> for io::Error {
    fn from(err: Error) -> Self {
        let kind = match &err {
            // The stored error is permanent, but std retries `Interrupted` forever.
            Error::Source(source) if source.kind() == ErrorKind::Interrupted => ErrorKind::Other,
            Error::Source(source) => source.kind(),
            Error::Closed => ErrorKind::Other,
            Error::NegativeOffset | Error::NegativePosition => ErrorKind::InvalidInput,
        };
        io::Error::new(kind, err)
    }
}
