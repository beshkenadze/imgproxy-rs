use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use http::Response;
use imgproxy_base::errctx::Result;
use imgproxy_fetcher::{Body, content_length};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use crate::errors::new_file_size_error;

/// Fails when `left` bytes are read, even if there is no more data.
struct HardLimitReader {
    r: Body,
    left: usize,
}

impl AsyncRead for HardLimitReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.left == 0 {
            return Poll::Ready(Err(new_file_size_error().into()));
        }

        let mut limited = ReadBuf::new(buf.initialize_unfilled_to(this.left.min(buf.remaining())));
        ready!(Pin::new(&mut this.r).poll_read(cx, &mut limited))?;

        let n = limited.filled().len();
        buf.advance(n);
        this.left -= n;

        Poll::Ready(Ok(()))
    }
}

/// Limits the size of the response body; 0 means no limit. A `Content-Length`
/// over the limit is an error at once, otherwise the body gets a hard limit.
pub(crate) fn limit_response_size(res: Response<Body>, limit: i64) -> Result<Response<Body>> {
    if limit == 0 {
        return Ok(res);
    }

    let size = content_length(&res);
    if size > limit {
        return Err(new_file_size_error());
    }

    Ok(res.map(|r| -> Body {
        let left = usize::try_from(limit).unwrap_or(0);
        if size > 0 && size == limit {
            // Go's body of a known length returns EOF together with the last
            // byte, so there the limit does not fire.
            Box::new(r.take(left as u64))
        } else {
            Box::new(HardLimitReader { r, left })
        }
    }))
}

#[cfg(test)]
mod tests {
    use http::header::CONTENT_LENGTH;

    use super::*;
    use crate::FileSizeError;

    async fn read(len: usize, content_length: Option<usize>, limit: i64) -> Result<usize> {
        let mut res = Response::builder();
        if let Some(content_length) = content_length {
            res = res.header(CONTENT_LENGTH, content_length);
        }
        let body: Body = Box::new(io::Cursor::new(vec![1; len]));
        let res = limit_response_size(res.body(body).unwrap(), limit)?;

        let mut data = Vec::new();
        res.into_body().read_to_end(&mut data).await?;
        Ok(data.len())
    }

    #[tokio::test]
    async fn limits() {
        assert_eq!(read(100, None, 0).await.unwrap(), 100);
        assert_eq!(read(100, None, 101).await.unwrap(), 100);
        assert_eq!(read(100, Some(100), 100).await.unwrap(), 100);
        assert_eq!(read(100, Some(100), 200).await.unwrap(), 100);

        // As in Go, without a length the end is not seen at the limit.
        for (content_length, limit) in [(None, 100), (None, 50), (Some(100), 99), (None, -1)] {
            let err = read(100, content_length, limit).await.unwrap_err();
            assert!(err.is::<FileSizeError>(), "{err:?}");
            assert_eq!(err.status_code(), 422);
            assert!(!err.should_report());
        }
    }
}
