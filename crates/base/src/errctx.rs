//! Port of the Go `errctx` package: an error that carries the HTTP status
//! code, the public message, the report flag and the docs URL next to the
//! error it wraps.
//!
//! Go models this with the `Error` interface plus the embeddable `TextError`
//! and `WrappedError`. Here every error is one [`Error`] struct that wraps a
//! typed inner error; match on the inner type with [`Error::downcast_ref`]
//! where the Go code uses `errors.As`.
//!
//! [`Error`] does not implement `std::error::Error`, so `?` converts any
//! standard error into it with the default context, like Go's `errctx.Wrap`.
//!
//! In Go an error with context passes through an `io.Reader` unchanged. Here
//! it travels inside an `std::io::Error` (`io::Error::from(err)`), and wrapping
//! that `io::Error`, or an error that has it in its `source()` chain, gives the
//! original [`Error`] back.

use std::backtrace::Backtrace;
use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::sync::Arc;

pub type Result<T, E = Error> = std::result::Result<T, E>;

const DEFAULT_STATUS_CODE: u16 = 500;
const DEFAULT_PUBLIC_MESSAGE: &str = "Internal error";

/// Longer chains of sources are not followed, so a cyclic one cannot hang.
const MAX_CHAIN: usize = 64;

/// `err`, the error inside it when it is an `io::Error`, and their sources:
/// what Go's `errors.As` visits.
fn chain<'a>(
    err: &'a (dyn StdError + 'static),
) -> impl Iterator<Item = &'a (dyn StdError + 'static)> {
    let mut next = Some(err);

    std::iter::from_fn(move || {
        let err = next?;
        next = match err.downcast_ref::<io::Error>().and_then(io::Error::get_ref) {
            Some(inner) => Some(inner as &(dyn StdError + 'static)),
            None => err.source(),
        };
        Some(err)
    })
    .take(MAX_CHAIN)
}

/// One pointer wide, so that `Result<T, Error>` stays cheap to return.
#[derive(Clone)]
pub struct Error(Box<Context>);

#[derive(Clone)]
struct Context {
    inner: Arc<dyn StdError + Send + Sync + 'static>,
    type_name: &'static str,
    prefix: String,
    status_code: u16,
    public_message: Cow<'static, str>,
    should_report: bool,
    docs_url: String,
    backtrace: Arc<Backtrace>,
}

/// An [`Error`] on its way through an `io::Error`.
#[derive(Debug)]
struct Carried(Error);

impl fmt::Display for Carried {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl StdError for Carried {}

/// The inner error of an [`Error`] made from a plain message (Go `TextError`).
#[derive(Debug)]
pub struct TextError(String);

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for TextError {}

impl Error {
    /// Wraps `err` with the default context: status 500, public message
    /// "Internal error", reported. An `err` that carries an [`Error`] gives
    /// that error back instead, as Go's `Wrap` does for an error with context.
    pub fn new<E>(err: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        if let Some(carried) = Self::carried_by(&err) {
            return carried;
        }

        Self(Box::new(Context {
            inner: Arc::new(err),
            type_name: std::any::type_name::<E>(),
            prefix: String::new(),
            status_code: DEFAULT_STATUS_CODE,
            public_message: Cow::Borrowed(DEFAULT_PUBLIC_MESSAGE),
            should_report: true,
            docs_url: String::new(),
            // Go records the stack of every error, whatever the environment.
            backtrace: Arc::new(Backtrace::force_capture()),
        }))
    }

    /// The [`Error`] that travels inside `err` or inside one of its sources.
    pub fn carried_by(err: &(dyn StdError + 'static)) -> Option<Self> {
        chain(err)
            .find_map(|err| err.downcast_ref::<Carried>())
            .map(|carried| carried.0.clone())
    }

    pub fn text(msg: impl Into<String>) -> Self {
        Self::new(TextError(msg.into()))
    }

    /// Prepends `prefix` to the message; a later prefix goes in front of an
    /// earlier one.
    pub fn with_prefix(mut self, prefix: impl AsRef<str>) -> Self {
        let prefix = prefix.as_ref();
        self.0.prefix = if self.0.prefix.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix}: {}", self.0.prefix)
        };
        self
    }

    pub fn with_status_code(mut self, code: u16) -> Self {
        self.0.status_code = code;
        self
    }

    pub fn with_public_message(mut self, msg: impl Into<Cow<'static, str>>) -> Self {
        self.0.public_message = msg.into();
        self
    }

    pub fn with_should_report(mut self, report: bool) -> Self {
        self.0.should_report = report;
        self
    }

    pub fn with_docs_url(mut self, url: impl Into<String>) -> Self {
        self.0.docs_url = url.into();
        self
    }

    pub fn status_code(&self) -> u16 {
        if self.0.status_code == 0 {
            DEFAULT_STATUS_CODE
        } else {
            self.0.status_code
        }
    }

    pub fn public_message(&self) -> &str {
        if self.0.public_message.is_empty() {
            DEFAULT_PUBLIC_MESSAGE
        } else {
            &self.0.public_message
        }
    }

    pub fn should_report(&self) -> bool {
        self.0.should_report
    }

    pub fn docs_url(&self) -> &str {
        &self.0.docs_url
    }

    /// The type name of the inner error (Go `errctx.ErrorType`).
    pub fn error_type(&self) -> &'static str {
        self.0.type_name
    }

    pub fn inner(&self) -> &(dyn StdError + Send + Sync + 'static) {
        &*self.0.inner
    }

    pub fn is<E: StdError + 'static>(&self) -> bool {
        self.downcast_ref::<E>().is_some()
    }

    /// The first error of type `E` among the inner error and its sources
    /// (Go `errors.As`).
    pub fn downcast_ref<E: StdError + 'static>(&self) -> Option<&E> {
        chain(&*self.0.inner).find_map(|err| err.downcast_ref::<E>())
    }

    pub fn format_stack(&self) -> String {
        self.0.backtrace.to_string()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.prefix.is_empty() {
            write!(f, "{}", self.0.inner)
        } else {
            write!(f, "{}: {}", self.0.prefix, self.0.inner)
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("type", &self.0.type_name)
            .field("message", &self.to_string())
            .field("status_code", &self.status_code())
            .field("public_message", &self.public_message())
            .field("should_report", &self.0.should_report)
            .finish()
    }
}

/// Lets an [`Error`] pass through `io::Read` and `AsyncRead`.
impl From<Error> for io::Error {
    fn from(err: Error) -> Self {
        io::Error::other(Carried(err))
    }
}

impl<E> From<E> for Error
where
    E: StdError + Send + Sync + 'static,
{
    fn from(err: E) -> Self {
        Self::new(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[derive(Debug)]
    struct NotFound;

    impl fmt::Display for NotFound {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("not found")
        }
    }

    impl StdError for NotFound {}

    #[test]
    fn default_context() {
        let err = Error::text("boom");

        assert_eq!(err.to_string(), "boom");
        assert_eq!(err.status_code(), 500);
        assert_eq!(err.public_message(), "Internal error");
        assert!(err.should_report());
        assert_eq!(err.docs_url(), "");
    }

    #[derive(Debug)]
    struct Stored(std::sync::Arc<io::Error>);

    impl fmt::Display for Stored {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl StdError for Stored {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            Some(&*self.0)
        }
    }

    fn too_big() -> Error {
        Error::new(NotFound)
            .with_status_code(422)
            .with_public_message("Invalid source image")
            .with_should_report(false)
    }

    #[test]
    fn error_survives_io_error() {
        let io_err = io::Error::from(too_big());
        assert_eq!(io_err.to_string(), "not found");

        let err = Error::from(io_err);
        assert!(err.is::<NotFound>());
        assert_eq!(err.status_code(), 422);
        assert_eq!(err.public_message(), "Invalid source image");
        assert!(!err.should_report());
    }

    #[test]
    fn error_survives_io_error_in_source_chain() {
        let stored = Stored(std::sync::Arc::new(io::Error::from(too_big())));

        let err = Error::from(stored);
        assert!(err.is::<NotFound>());
        assert_eq!(err.status_code(), 422);
    }

    #[test]
    fn plain_io_error_is_wrapped() {
        let err = Error::from(io::Error::new(io::ErrorKind::UnexpectedEof, "eof"));
        assert!(err.is::<io::Error>());
        assert_eq!(err.status_code(), 500);
    }

    #[test]
    fn downcast_follows_sources() {
        let stored = Stored(std::sync::Arc::new(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            NotFound,
        )));
        let err = Error::new(stored);

        assert!(err.is::<Stored>());
        assert!(err.is::<io::Error>());
        assert!(err.downcast_ref::<NotFound>().is_some());
        assert!(!err.is::<TextError>());
    }

    #[test]
    fn cyclic_sources_end() {
        #[derive(Debug)]
        struct Cyclic;

        impl fmt::Display for Cyclic {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("cyclic")
            }
        }

        impl StdError for Cyclic {
            fn source(&self) -> Option<&(dyn StdError + 'static)> {
                Some(self)
            }
        }

        let err = Error::new(Cyclic);
        assert!(!err.is::<NotFound>());
    }

    #[test]
    fn stack_is_always_captured() {
        let stack = Error::text("boom").format_stack();
        assert!(stack.contains("stack_is_always_captured"), "{stack}");
    }

    #[test]
    fn clone_keeps_context() {
        let err = too_big().with_prefix("can't download image");
        let clone = err.clone();

        assert_eq!(clone.to_string(), "can't download image: not found");
        assert_eq!(clone.status_code(), 422);
        assert!(clone.is::<NotFound>());
    }

    #[test]
    fn error_is_one_pointer_wide() {
        assert_eq!(std::mem::size_of::<Error>(), std::mem::size_of::<usize>());
    }

    #[test]
    fn options_override_context() {
        let err = Error::new(NotFound)
            .with_status_code(404)
            .with_public_message("Not found")
            .with_should_report(false)
            .with_docs_url("https://docs.example/errors");

        assert_eq!(err.status_code(), 404);
        assert_eq!(err.public_message(), "Not found");
        assert!(!err.should_report());
        assert_eq!(err.docs_url(), "https://docs.example/errors");
    }

    #[test]
    fn empty_context_values_fall_back_to_defaults() {
        let err = Error::text("boom")
            .with_status_code(0)
            .with_public_message("");

        assert_eq!(err.status_code(), 500);
        assert_eq!(err.public_message(), "Internal error");
    }

    #[test]
    fn later_prefix_goes_first() {
        let err = Error::text("boom")
            .with_prefix("inner")
            .with_prefix("outer");

        assert_eq!(err.to_string(), "outer: inner: boom");
    }

    #[test]
    fn downcast_matches_the_inner_type_only() {
        let err = Error::new(NotFound).with_prefix("lookup");

        assert!(err.is::<NotFound>());
        assert!(err.downcast_ref::<NotFound>().is_some());
        assert!(!err.is::<TextError>());
        assert!(err.error_type().ends_with("NotFound"));
    }

    #[test]
    fn question_mark_wraps_std_errors_and_keeps_errctx_errors() {
        fn io_failure() -> Result<()> {
            Err(io::Error::other("disk"))?;
            Ok(())
        }

        fn forwards() -> Result<()> {
            Err(Error::new(NotFound).with_status_code(404))?;
            Ok(())
        }

        let err = io_failure().unwrap_err();
        assert!(err.is::<io::Error>());
        assert_eq!(err.status_code(), 500);

        assert_eq!(forwards().unwrap_err().status_code(), 404);
    }
}
