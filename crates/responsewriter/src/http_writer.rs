//! The response half of Go's `net/http` server: what a handler writes becomes
//! an [`http::Response`] with a streamed body.
//!
//! As in Go, the head is held back until 2048 bytes of the body are written or
//! the handler ends, so a small response always has a `Content-Length`. If the
//! writer is dropped without [`HttpResponseWriter::finish`], the response is
//! aborted: the client gets no response, or a truncated one.

use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use http::header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, TRANSFER_ENCODING};
use http::{HeaderMap, HeaderValue, Method, Response, StatusCode};
use http_body::Frame;
use imgproxy_httpheaders::detect_content_type;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Go `bufferBeforeChunkingSize`.
const BUFFER_SIZE: usize = 2048;

/// The write deadline of a connection (Go `net.Conn.SetWriteDeadline`). The
/// connection has to enforce it: the body is not even polled while the client
/// does not read.
#[derive(Clone, Debug, Default)]
pub struct WriteDeadline(Arc<Mutex<Option<Instant>>>);

impl WriteDeadline {
    pub fn set(&self, deadline: Option<Instant>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = deadline;
    }

    pub fn get(&self) -> Option<Instant> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn expired(&self) -> bool {
        self.get()
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
}

/// Why a part of the body was not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// Go `http.ErrBodyNotAllowed`, e.g. for a 304.
    BodyNotAllowed,
    /// Go `http.ErrContentLength`.
    ContentLength,
    /// The write deadline is exceeded.
    Timeout,
    /// The client is gone.
    Closed,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BodyNotAllowed => {
                "http: request method or response status code does not allow body"
            }
            Self::ContentLength => "http: wrote more than the declared Content-Length",
            Self::Timeout => "write: i/o timeout",
            Self::Closed => "write: broken pipe",
        })
    }
}

impl std::error::Error for WriteError {}

/// The handler ended without finishing the response.
#[derive(Debug)]
pub struct Aborted;

impl fmt::Display for Aborted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the response is aborted")
    }
}

impl std::error::Error for Aborted {}

/// Creates the writer for one request, and the response that comes out of it.
/// `disconnected` is cancelled if the response is dropped before its end.
pub fn new_response(
    method: &Method,
    write_deadline: WriteDeadline,
    disconnected: CancellationToken,
) -> (HttpResponseWriter, PendingResponse) {
    let (head_tx, head_rx) = oneshot::channel();

    let writer = HttpResponseWriter {
        is_head: method == Method::HEAD,
        header: HeaderMap::new(),
        written_head: None,
        content_length: None,
        written: 0,
        buf: BytesMut::new(),
        head_tx: Some(head_tx),
        body_tx: None,
        finished: Arc::new(AtomicBool::new(false)),
        write_deadline,
        disconnected: disconnected.clone(),
    };
    let response = PendingResponse {
        head_rx,
        disconnected: Some(disconnected),
    };

    (writer, response)
}

/// Go `http.ResponseWriter`.
pub struct HttpResponseWriter {
    is_head: bool,
    header: HeaderMap,
    /// The status and the snapshot of the headers that `write_header` took.
    written_head: Option<(StatusCode, HeaderMap)>,
    content_length: Option<u64>,
    written: u64,
    buf: BytesMut,
    /// Taken when the head goes to the client.
    head_tx: Option<oneshot::Sender<Response<ResponseBody>>>,
    body_tx: Option<mpsc::Sender<Bytes>>,
    finished: Arc<AtomicBool>,
    write_deadline: WriteDeadline,
    disconnected: CancellationToken,
}

impl HttpResponseWriter {
    /// Changes made after `write_header` have no effect.
    pub fn header(&mut self) -> &mut HeaderMap {
        &mut self.header
    }

    pub fn set_write_deadline(&self, deadline: Instant) {
        self.write_deadline.set(Some(deadline));
    }

    /// # Panics
    ///
    /// Panics if the code is not in the range 100..=999, as in Go.
    pub fn write_header(&mut self, status_code: u16) {
        if self.written_head.is_some() {
            tracing::error!(
                source = "http_server",
                "http: superfluous response.WriteHeader call"
            );
            return;
        }

        let Ok(status) = StatusCode::from_u16(status_code) else {
            panic!("invalid WriteHeader code {status_code}");
        };

        let mut header = self.header.clone();
        if let Some(value) = header.get(CONTENT_LENGTH) {
            self.content_length = value.to_str().ok().and_then(|v| v.trim().parse().ok());
            if self.content_length.is_none() {
                tracing::error!(
                    source = "http_server",
                    "http: invalid Content-Length of {value:?}"
                );
                header.remove(CONTENT_LENGTH);
            }
        }

        self.written_head = Some((status, header));
    }

    fn body_allowed(&self) -> bool {
        self.written_head
            .as_ref()
            .is_none_or(|(status, _)| body_allowed_for_status(*status))
    }

    /// Waits while the client is slower than the handler.
    pub async fn write(&mut self, data: impl Into<Bytes>) -> Result<(), WriteError> {
        self.write_bytes(data.into()).await
    }

    async fn write_bytes(&mut self, data: Bytes) -> Result<(), WriteError> {
        if self.written_head.is_none() {
            self.write_header(200);
        }
        if data.is_empty() {
            return Ok(());
        }
        if !self.body_allowed() {
            return Err(WriteError::BodyNotAllowed);
        }

        self.written += data.len() as u64;
        if self.content_length.is_some_and(|cl| self.written > cl) {
            return Err(WriteError::ContentLength);
        }

        // Go `bufio.Writer.Write`: the buffer goes out full, and a write that
        // does not fit into an empty one goes out as it is. The first chunk
        // matters: the content type is sniffed from it.
        let mut data = data;
        while data.len() > BUFFER_SIZE - self.buf.len() {
            if self.buf.is_empty() {
                return self.send(data).await;
            }
            let room = BUFFER_SIZE - self.buf.len();
            self.buf.extend_from_slice(&data.split_to(room));
            self.flush_buf().await?;
        }
        self.buf.extend_from_slice(&data);
        Ok(())
    }

    async fn flush_buf(&mut self) -> Result<(), WriteError> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let buf = self.buf.split().freeze();
        self.send(buf).await
    }

    async fn send(&mut self, data: Bytes) -> Result<(), WriteError> {
        if self.head_tx.is_some() {
            self.send_head(data, false);
            return Ok(());
        }
        if self.is_head {
            return Ok(());
        }

        let sent = match &self.body_tx {
            Some(tx) => tx.send(data).await.is_ok(),
            None => false,
        };
        if sent {
            Ok(())
        } else if self.write_deadline.expired() {
            Err(WriteError::Timeout)
        } else {
            Err(WriteError::Closed)
        }
    }

    /// Sends the head with the first part of the body, which is the whole body
    /// if the handler is `done`.
    fn send_head(&mut self, first: Bytes, done: bool) {
        let (Some(head_tx), Some((status, mut header))) =
            (self.head_tx.take(), self.written_head.clone())
        else {
            return;
        };

        let not_empty = |value: &HeaderValue| !value.is_empty();
        let has_te = header.get(TRANSFER_ENCODING).is_some_and(not_empty);
        // The connection chooses between chunks and closing by itself.
        header.remove(TRANSFER_ENCODING);

        let body_allowed = body_allowed_for_status(status);
        if !body_allowed {
            header.remove(CONTENT_LENGTH);
            if status == StatusCode::NOT_MODIFIED {
                header.remove(CONTENT_TYPE);
            }
        } else {
            if done && self.content_length.is_none() && (!self.is_head || !first.is_empty()) {
                header.insert(CONTENT_LENGTH, HeaderValue::from(first.len()));
            }

            // Go `chunkWriter.writeHeader`: a response without a type gets the
            // one that its first chunk suggests.
            let has_ce = header.get(CONTENT_ENCODING).is_some_and(not_empty);
            if !has_ce && !has_te && !header.contains_key(CONTENT_TYPE) && !first.is_empty() {
                header.insert(
                    CONTENT_TYPE,
                    HeaderValue::from_static(detect_content_type(&first)),
                );
            }
        }

        let has_body = body_allowed && !self.is_head;
        let mut rx = None;
        if has_body && !done {
            let (tx, body_rx) = mpsc::channel(1);
            self.body_tx = Some(tx);
            rx = Some(body_rx);
        }
        if done {
            self.finished.store(true, Ordering::Release);
        }

        let mut response = Response::new(ResponseBody {
            first: Some(first).filter(|first| has_body && !first.is_empty()),
            rx,
            finished: Arc::clone(&self.finished),
            remaining: self.content_length,
            complete: !has_body,
            disconnected: self.disconnected.clone(),
        });
        *response.status_mut() = status;
        *response.headers_mut() = header;

        // If the client is gone, the dropped body makes the next write fail.
        let _ = head_tx.send(response);
    }

    /// Ends the response (Go `finishRequest`). Writes a plain 200 if the
    /// handler wrote nothing.
    pub async fn finish(&mut self) {
        if self.written_head.is_none() {
            self.write_header(200);
        }

        if self.head_tx.is_some() {
            let first = self.buf.split().freeze();
            self.send_head(first, true);
        } else {
            // The client is gone if this fails, so there is nobody to tell.
            let _ = self.flush_buf().await;
            self.finished.store(true, Ordering::Release);
        }
        self.body_tx = None;
    }
}

fn body_allowed_for_status(status: StatusCode) -> bool {
    !status.is_informational()
        && status != StatusCode::NO_CONTENT
        && status != StatusCode::NOT_MODIFIED
}

/// Resolves when the head of the response is ready.
pub struct PendingResponse {
    head_rx: oneshot::Receiver<Response<ResponseBody>>,
    /// `None` when the body has taken over the watch for a disconnect.
    disconnected: Option<CancellationToken>,
}

impl Future for PendingResponse {
    type Output = Result<Response<ResponseBody>, Aborted>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let head = ready!(Pin::new(&mut self.head_rx).poll(cx));
        self.disconnected = None;
        Poll::Ready(head.map_err(|_| Aborted))
    }
}

impl Drop for PendingResponse {
    fn drop(&mut self) {
        if let Some(disconnected) = &self.disconnected {
            disconnected.cancel();
        }
    }
}

/// The body of a response. It fails if the handler does not finish it, which
/// makes the server cut the connection.
pub struct ResponseBody {
    first: Option<Bytes>,
    rx: Option<mpsc::Receiver<Bytes>>,
    finished: Arc<AtomicBool>,
    /// What is left of the declared `Content-Length`.
    remaining: Option<u64>,
    complete: bool,
    disconnected: CancellationToken,
}

impl http_body::Body for ResponseBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        let mut data = self.first.take();
        if data.is_none()
            && let Some(rx) = &mut self.rx
        {
            data = ready!(rx.poll_recv(cx));
        }

        if let Some(data) = data {
            if let Some(remaining) = &mut self.remaining {
                *remaining -= data.len() as u64;
                self.complete = self.remaining == Some(0);
            }
            return Poll::Ready(Some(Ok(Frame::data(data))));
        }

        self.complete = true;
        Poll::Ready(if self.finished.load(Ordering::Acquire) {
            None
        } else {
            Some(Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                Aborted,
            )))
        })
    }

    fn is_end_stream(&self) -> bool {
        self.complete
    }
}

impl Drop for ResponseBody {
    fn drop(&mut self) {
        // A server drops the body as soon as it has the whole Content-Length,
        // while the handler can still be at work.
        if !self.complete {
            self.disconnected.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use http_body_util::BodyExt;

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn response() -> (HttpResponseWriter, PendingResponse) {
        new_response(
            &Method::GET,
            WriteDeadline::default(),
            CancellationToken::new(),
        )
    }

    async fn content_type(
        header: &[(http::HeaderName, &'static str)],
        body: &'static [u8],
    ) -> Option<String> {
        let (mut w, res) = response();
        for (name, value) in header {
            w.header()
                .insert(name.clone(), HeaderValue::from_static(value));
        }
        w.write(body).await.unwrap();
        w.finish().await;

        let res = res.await.unwrap();
        res.headers()
            .get(CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_owned())
    }

    /// Go `chunkWriter.writeHeader`.
    #[tokio::test]
    async fn content_type_is_sniffed_from_the_first_chunk() {
        assert_eq!(content_type(&[], PNG).await.as_deref(), Some("image/png"));
        assert_eq!(
            content_type(&[], b"OK").await.as_deref(),
            Some("text/plain; charset=utf-8")
        );

        assert_eq!(content_type(&[], b"").await, None);
        assert_eq!(
            content_type(&[(CONTENT_TYPE, "a/b")], PNG).await.as_deref(),
            Some("a/b")
        );
        assert_eq!(content_type(&[(CONTENT_ENCODING, "gzip")], PNG).await, None);
        assert_eq!(
            content_type(&[(TRANSFER_ENCODING, "chunked")], PNG).await,
            None
        );
    }

    /// Go `bufio.Writer`: a write that does not fit fills the buffer first, so
    /// the first chunk, which the type is sniffed from, has 2048 bytes.
    #[tokio::test]
    async fn the_first_chunk_is_a_full_buffer() {
        let (mut w, res) = response();
        w.write(&b"text"[..]).await.unwrap();
        w.write(vec![0; 3000]).await.unwrap();
        w.finish().await;

        let mut res = res.await.unwrap();
        assert_eq!(
            res.headers().get(CONTENT_TYPE).unwrap(),
            "application/octet-stream"
        );

        let first = res.body_mut().frame().await.unwrap().unwrap();
        assert_eq!(first.into_data().unwrap().len(), BUFFER_SIZE);
        let rest = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(rest.len(), 4 + 3000 - BUFFER_SIZE);
    }
}
