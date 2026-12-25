//! Port of `server/timer.go` on top of [`imgproxy_base::context`].

use std::error::Error as StdError;
use std::io;
use std::time::{Duration, Instant};

pub use imgproxy_base::context::ContextError;
use imgproxy_base::{context, errctx};
use imgproxy_meta::Meta;
use tokio_util::sync::CancellationToken;

use crate::errors::{new_request_cancelled_error, new_request_timeout_error};

/// Go `errors.Is(err, context.Canceled)`.
pub fn is_canceled(err: &errctx::Error) -> bool {
    any_in_chain(err, |e| {
        e.downcast_ref::<ContextError>() == Some(&ContextError::Canceled)
    })
}

/// Go `errors.Is(err, context.DeadlineExceeded)`. An elapsed `tokio` timeout
/// counts too.
pub fn is_deadline_exceeded(err: &errctx::Error) -> bool {
    any_in_chain(err, |e| {
        e.downcast_ref::<ContextError>() == Some(&ContextError::DeadlineExceeded)
            || e.is::<tokio::time::error::Elapsed>()
    })
}

fn any_in_chain(err: &errctx::Error, pred: impl Fn(&(dyn StdError + 'static)) -> bool) -> bool {
    let first: &(dyn StdError + 'static) = err.inner();
    std::iter::successors(Some(first), |&err| cause(err)).any(pred)
}

/// Go `errors.Unwrap`.
pub(crate) fn cause<'a>(err: &'a (dyn StdError + 'static)) -> Option<&'a (dyn StdError + 'static)> {
    // `io::Error::source` skips the error that it wraps.
    match err.downcast_ref::<io::Error>().and_then(io::Error::get_ref) {
        Some(inner) => Some(inner),
        None => err.source(),
    }
}

/// The context of a request: its metadata, start time, deadline and
/// cancellation. Cheap to clone; clones share the state.
///
/// It ends when the deadline passes, the client disconnects or the handler
/// returns. As in Go, that does not stop the handler: long work has to call
/// [`Context::check_timeout`] or wait on [`Context::cancelled`].
#[derive(Clone, Debug)]
pub struct Context {
    ctx: context::Context,
    meta: Meta,
    started: Option<Instant>,
}

impl Context {
    /// Go `context.Background()`: never ends and carries no metadata.
    pub fn background() -> Self {
        Self::new(CancellationToken::new())
    }

    /// A context without a deadline that ends with `token`.
    pub fn new(token: CancellationToken) -> Self {
        Self {
            ctx: context::Context::new(token),
            meta: Meta::background(),
            started: None,
        }
    }

    /// Go `StartRequestTimer`: a child that remembers the current time and
    /// ends after `timeout`.
    pub fn start_request_timer(&self, timeout: Duration) -> Self {
        Self {
            ctx: self.ctx.with_timeout(timeout),
            meta: self.meta.clone(),
            started: Some(Instant::now()),
        }
    }

    pub fn with_meta(&self, meta: Meta) -> Self {
        Self {
            meta,
            ..self.clone()
        }
    }

    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    /// The cancellation and the deadline alone, for code below the server:
    /// a download is a child of it, as of the request context in Go.
    pub fn base(&self) -> &context::Context {
        &self.ctx
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.ctx.deadline().map(tokio::time::Instant::into_std)
    }

    /// Cancelled once the context has ended. Pass it to code that knows only
    /// tokens; do not cancel it, use [`Context::cancel`]. The deadline cancels
    /// it only when something watches the context: the router does, and so
    /// do [`Context::cancelled`] and [`Context::err`].
    pub fn token(&self) -> &CancellationToken {
        self.ctx.token()
    }

    pub fn cancel(&self) {
        self.ctx.cancel();
    }

    /// Waits until the context ends: it is cancelled or its deadline passes.
    pub async fn cancelled(&self) {
        self.ctx.clone().done().await;
    }

    /// Go `ctx.Err()`.
    pub fn err(&self) -> Option<ContextError> {
        self.ctx.err()
    }

    /// Go `RequestDuration`: the time since the start of the request.
    pub fn request_duration(&self) -> Duration {
        self.started.map(|s| s.elapsed()).unwrap_or_default()
    }

    /// Go `CheckTimeout`: an error if the context has ended.
    pub fn check_timeout(&self) -> Option<errctx::Error> {
        let after = self.request_duration();

        self.err().map(|err| match err {
            ContextError::Canceled => new_request_cancelled_error(after),
            ContextError::DeadlineExceeded => new_request_timeout_error(after),
        })
    }
}
