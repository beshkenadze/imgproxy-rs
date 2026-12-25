//! The deadlines that Go's `net/http` sets on a connection.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker, ready};
use std::time::Duration;

use bytes::Bytes;
use hyper::body::{Body, Frame};
use imgproxy_responsewriter::{ResponseBody, WriteDeadline};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep, sleep};

#[derive(Default)]
pub(crate) struct ConnState {
    in_request: AtomicBool,
    finished_requests: AtomicUsize,
    /// The task of the connection.
    waker: Mutex<Option<Waker>>,
    pub(crate) write_deadline: WriteDeadline,
}

impl ConnState {
    fn waker(&self) -> MutexGuard<'_, Option<Waker>> {
        self.waker.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Turns the read deadlines off for the time of a request.
pub(crate) struct RequestGuard(Arc<ConnState>);

impl RequestGuard {
    pub(crate) fn new(state: &Arc<ConnState>) -> Self {
        state.in_request.store(true, Ordering::Release);
        state.write_deadline.set(None);
        Self(Arc::clone(state))
    }
}

impl Drop for RequestGuard {
    fn drop(&mut self) {
        self.0.finished_requests.fetch_add(1, Ordering::Relaxed);
        self.0.in_request.store(false, Ordering::Release);

        // `hyper` does not read again by itself, so the idle timeout would not
        // start.
        if let Some(waker) = self.0.waker().take() {
            waker.wake();
        }
    }
}

/// A response body that keeps the request open.
pub(crate) struct GuardedBody {
    pub(crate) inner: ResponseBody,
    pub(crate) _guard: RequestGuard,
}

impl Body for GuardedBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
}

/// A connection that fails a read after `read_timeout` (Go
/// `Server.ReadTimeout`) or, between requests, after `idle_timeout`, and a
/// write after the write deadline.
///
/// `hyper` has a header timeout, but it runs while the connection is idle, too.
pub(crate) struct TimeoutStream<S> {
    inner: S,
    state: Arc<ConnState>,
    read_timeout: Duration,
    idle_timeout: Duration,
    /// Waits for the first byte of the next request.
    idle: bool,
    seen_requests: usize,
    read_sleep: Pin<Box<Sleep>>,
    write_sleep: Pin<Box<Sleep>>,
}

impl<S> TimeoutStream<S> {
    pub(crate) fn new(
        inner: S,
        state: Arc<ConnState>,
        read_timeout: Duration,
        idle_timeout: Duration,
    ) -> Self {
        Self {
            inner,
            state,
            read_timeout,
            idle_timeout,
            // Go gives a new connection the read timeout, not the idle one.
            idle: false,
            seen_requests: 0,
            read_sleep: Box::pin(sleep(read_timeout)),
            write_sleep: Box::pin(sleep(Duration::ZERO)),
        }
    }

    fn poll_write_with<T>(
        &mut self,
        cx: &mut Context<'_>,
        write: impl FnOnce(&mut S, &mut Context<'_>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let deadline = self.state.write_deadline.get().map(Instant::from_std);
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Poll::Ready(Err(timeout_error()));
        }

        let result = write(&mut self.inner, cx);

        if result.is_pending()
            && let Some(deadline) = deadline
        {
            if self.write_sleep.deadline() != deadline {
                self.write_sleep.as_mut().reset(deadline);
            }
            ready!(self.write_sleep.as_mut().poll(cx));
            return Poll::Ready(Err(timeout_error()));
        }

        result
    }
}

fn timeout_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "i/o timeout")
}

impl<S: AsyncRead + Unpin> AsyncRead for TimeoutStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;

        {
            let mut waker = this.state.waker();
            if !waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
                *waker = Some(cx.waker().clone());
            }
        }

        if this.state.in_request.load(Ordering::Acquire) {
            // Without a deadline, a read only detects that the client is gone.
            return Pin::new(&mut this.inner).poll_read(cx, buf);
        }

        let finished_requests = this.state.finished_requests.load(Ordering::Relaxed);
        if this.seen_requests != finished_requests {
            this.seen_requests = finished_requests;
            this.idle = true;
            let deadline = Instant::now() + this.idle_timeout;
            this.read_sleep.as_mut().reset(deadline);
        }

        let filled = buf.filled().len();
        if let Poll::Ready(result) = Pin::new(&mut this.inner).poll_read(cx, buf) {
            if this.idle && buf.filled().len() > filled {
                this.idle = false;
                let deadline = Instant::now() + this.read_timeout;
                this.read_sleep.as_mut().reset(deadline);
            }
            return Poll::Ready(result);
        }

        ready!(this.read_sleep.as_mut().poll(cx));
        Poll::Ready(Err(timeout_error()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TimeoutStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_with(cx, |inner, cx| Pin::new(inner).poll_write(cx, buf))
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_with(cx, |inner, cx| {
            Pin::new(inner).poll_write_vectored(cx, bufs)
        })
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
