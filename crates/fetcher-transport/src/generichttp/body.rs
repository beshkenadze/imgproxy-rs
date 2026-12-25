use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::task::{Poll, ready};

use imgproxy_base::errctx::Error;
use imgproxy_storage::{Context, ContextError};
use tokio::io::{AsyncRead, ReadBuf};

use super::errors::TransportError;
use crate::error_chain;

/// The body of an HTTP response. The context of the request limits the reading
/// too: when it is done, the download stops and the reads fail.
pub(crate) struct HttpBody<R> {
    state: State<R>,
    ctx_done: Pin<Box<dyn Future<Output = ContextError> + Send>>,
    ends_with_connection: bool,
}

enum State<R> {
    Reading(Pin<Box<R>>),
    Finished,
    Failed(ContextError),
}

impl<R> HttpBody<R> {
    pub(crate) fn new(reader: R, ctx: &Context, ends_with_connection: bool) -> Self {
        Self {
            state: State::Reading(Box::pin(reader)),
            ctx_done: Box::pin(ctx.clone().done()),
            ends_with_connection,
        }
    }
}

impl<R: AsyncRead> AsyncRead for HttpBody<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();

        if matches!(this.state, State::Reading(_))
            && let Poll::Ready(err) = this.ctx_done.as_mut().poll(cx)
        {
            // Dropping the reader closes the connection.
            this.state = State::Failed(err);
        }

        let reader = match &mut this.state {
            State::Reading(reader) => reader,
            State::Finished => return Poll::Ready(Ok(())),
            State::Failed(err) => return Poll::Ready(Err(Error::new(*err).into())),
        };

        let filled = buf.filled().len();
        let has_space = buf.remaining() > 0;

        match ready!(reader.as_mut().poll_read(cx, buf)) {
            Ok(()) => {
                if has_space && buf.filled().len() == filled {
                    this.state = State::Finished;
                }
                Poll::Ready(Ok(()))
            }
            // Many servers close a TLS connection without the close_notify
            // alert. Go accepts it as the end of the data.
            Err(err) if this.ends_with_connection && is_missing_close_notify(&err) => {
                this.state = State::Finished;
                Poll::Ready(Ok(()))
            }
            Err(err) => Poll::Ready(Err(convert_error(err))),
        }
    }
}

fn is_missing_close_notify(err: &io::Error) -> bool {
    error_chain(err).any(|err| {
        err.downcast_ref::<io::Error>().is_some_and(|err| {
            err.kind() == ErrorKind::UnexpectedEof && err.to_string().contains("close_notify")
        })
    })
}

/// Gives the error the kind that `fetcher::wrap_error` looks for: the errors of
/// the client library do not leave this crate.
fn convert_error(err: io::Error) -> io::Error {
    let is_truncated = error_chain(&err).any(|err| {
        err.downcast_ref::<io::Error>()
            .is_some_and(|err| err.kind() == ErrorKind::UnexpectedEof)
            || err
                .downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_incomplete_message)
    });
    if is_truncated {
        return io::Error::new(ErrorKind::UnexpectedEof, "unexpected EOF");
    }

    let is_timeout = error_chain(&err)
        .find_map(|err| err.downcast_ref::<TransportError>())
        .is_some_and(|err| err.0.is_timeout());
    if is_timeout {
        return io::Error::new(ErrorKind::TimedOut, err);
    }

    err
}
