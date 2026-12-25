//! The part of Go's `context.Context` that the port needs: cancellation, a
//! deadline and the reason why the context ended.

use std::error::Error as StdError;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Why a context ended: Go `context.Canceled` and `context.DeadlineExceeded`.
/// An error that has it in its `source()` chain is what Go matches with
/// `errors.Is`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextError {
    Canceled,
    DeadlineExceeded,
}

impl fmt::Display for ContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Canceled => "context canceled",
            Self::DeadlineExceeded => "context deadline exceeded",
        })
    }
}

impl StdError for ContextError {}

/// Cheap to clone; clones share the state.
///
/// Go ends a context with a timer at its deadline and with a callback of its
/// parent. Here a task of the current tokio runtime waits for both, so the
/// reason is the one that came first and [`Context::token`] is cancelled at
/// the deadline. A context made outside a runtime has no such task: it ends
/// when somebody asks ([`Context::err`]).
#[derive(Clone, Debug, Default)]
pub struct Context {
    token: CancellationToken,
    deadline: Option<Instant>,
    /// The first reason stays, as in Go. The lock is held while the token is
    /// cancelled, so nobody sees a reason with a token that is not cancelled.
    cause: Arc<Mutex<Option<ContextError>>>,
    parent: Option<Arc<Context>>,
}

impl Context {
    /// Go `context.Background()`.
    pub fn background() -> Self {
        Self::default()
    }

    /// A context without a deadline that ends when `token` is cancelled.
    pub fn new(token: CancellationToken) -> Self {
        Self {
            token,
            ..Self::default()
        }
    }

    /// Go `context.WithTimeout`: the child ends after `timeout`, or with the
    /// parent and for the parent's reason. Ending the child does not end the
    /// parent.
    pub fn with_timeout(&self, timeout: Duration) -> Self {
        let deadline = Instant::now().checked_add(timeout);

        let ctx = Self {
            token: self.token.child_token(),
            deadline: self.deadline.into_iter().chain(deadline).min(),
            cause: Arc::default(),
            parent: Some(Arc::new(self.clone())),
        };

        // Go's timer. The task ends with the context: call `cancel` when the
        // work is over, as Go code calls the `cancel` of `WithTimeout`.
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(ctx.clone().done());
        }

        ctx
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Cancelled once the context has ended. Pass it to code that knows only
    /// tokens; to end the context, call [`Context::cancel`].
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    /// Go `cancel()`: does nothing to a context that has ended.
    pub fn cancel(&self) {
        if self.err().is_none() {
            self.end(ContextError::Canceled);
        }
    }

    /// Go `ctx.Err()`.
    pub fn err(&self) -> Option<ContextError> {
        if let Some(cause) = *self.cause() {
            return Some(cause);
        }

        let cause = match self.parent.as_ref().and_then(|parent| parent.err()) {
            Some(cause) => cause,
            None if self.deadline.is_some_and(|d| Instant::now() >= d) => {
                ContextError::DeadlineExceeded
            }
            // Somebody cancelled the token itself.
            None if self.token.is_cancelled() => ContextError::Canceled,
            None => return None,
        };

        Some(self.end(cause))
    }

    fn end(&self, cause: ContextError) -> ContextError {
        let mut first = self.cause();
        let cause = *first.get_or_insert(cause);
        self.token.cancel();
        cause
    }

    fn cause(&self) -> std::sync::MutexGuard<'_, Option<ContextError>> {
        self.cause.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Go `<-ctx.Done()`, then `ctx.Err()`.
    pub async fn done(self) -> ContextError {
        match self.deadline {
            Some(deadline) => {
                let _ = tokio::time::timeout_at(deadline, self.token.cancelled()).await;
            }
            None => self.token.cancelled().await,
        }

        // The token is cancelled or the deadline has passed: there is a reason.
        self.err().unwrap_or(ContextError::Canceled)
    }

    /// Runs `fut` until the context is done, then drops it.
    pub async fn run<F: Future>(&self, fut: F) -> Result<F::Output, ContextError> {
        tokio::select! {
            biased;
            err = self.clone().done() => Err(err),
            out = fut => Ok(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use super::ContextError::{Canceled, DeadlineExceeded};
    use super::*;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_and_cancellation() {
        let parent = Context::background();
        let child = parent.with_timeout(secs(5));
        let grandchild = child.with_timeout(secs(60));

        assert_eq!(child.run(async { 1 }).await, Ok(1));
        assert_eq!(grandchild.run(pending::<()>()).await, Err(DeadlineExceeded));

        // The child ended at its deadline; Go keeps the first reason.
        child.cancel();
        assert_eq!(child.run(async { 1 }).await, Err(DeadlineExceeded));
        assert_eq!(parent.err(), None);

        let sibling = parent.with_timeout(secs(5));
        assert_eq!(sibling.run(async { 1 }).await, Ok(1));
        sibling.cancel();
        assert_eq!(sibling.err(), Some(Canceled));
        assert_eq!(parent.err(), None);

        parent.cancel();
        let late = parent.with_timeout(secs(5));
        assert_eq!(late.run(async { 1 }).await, Err(Canceled));
    }

    /// A request with a deadline starts a download with its own one.
    #[tokio::test(start_paused = true)]
    async fn the_child_ends_for_the_reason_of_the_parent() {
        let request = Context::background().with_timeout(secs(10));
        let download = request.with_timeout(secs(60));

        assert_eq!(download.clone().done().await, DeadlineExceeded);
        assert_eq!(request.err(), Some(DeadlineExceeded));
        assert!(request.token().is_cancelled());

        // The client disconnects: the server cancels the token of the
        // connection.
        let connection = CancellationToken::new();
        let request = Context::new(connection.clone()).with_timeout(secs(10));
        let download = request.with_timeout(secs(5));

        connection.cancel();
        assert_eq!(download.done().await, Canceled);
        assert_eq!(request.err(), Some(Canceled));
    }

    #[tokio::test(start_paused = true)]
    async fn the_deadline_cancels_the_token_by_itself() {
        let ctx = Context::background().with_timeout(secs(1));
        let token = ctx.token().clone();

        // Somebody who knows only the token.
        tokio::time::timeout(secs(5), token.cancelled())
            .await
            .expect("the deadline must cancel the token");
        assert_eq!(ctx.err(), Some(DeadlineExceeded));
    }

    /// The reason is the one that came first, also when nobody asked then.
    #[tokio::test(start_paused = true)]
    async fn the_first_reason_stays() {
        let parent = Context::background().with_timeout(secs(60));
        let child = parent.with_timeout(secs(1));
        tokio::time::sleep(secs(2)).await;
        parent.cancel();
        assert_eq!(child.err(), Some(DeadlineExceeded));
        assert_eq!(parent.err(), Some(Canceled));

        // The handler returns and the router cancels the token; a clone that
        // somebody kept is asked after the deadline.
        let request = Context::background().with_timeout(secs(10));
        request.token().cancel();
        tokio::time::sleep(secs(11)).await;
        assert_eq!(request.err(), Some(Canceled));
    }

    /// Outside a runtime there is no timer: the context ends when asked.
    #[test]
    fn without_a_runtime() {
        let ctx = Context::background().with_timeout(Duration::ZERO);
        assert_eq!(ctx.err(), Some(DeadlineExceeded));
        assert!(ctx.token().is_cancelled());

        let ctx = Context::background().with_timeout(secs(60));
        assert_eq!(ctx.err(), None);
        ctx.cancel();
        assert_eq!(ctx.err(), Some(Canceled));
    }
}
