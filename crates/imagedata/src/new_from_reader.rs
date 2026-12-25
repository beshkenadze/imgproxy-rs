use std::io::{self, Read};

use imgproxy_asyncbuffer::{self as asyncbuffer, AsyncBuffer, FinishFn};
use imgproxy_base::errctx::Result;
use imgproxy_base::imath::min_non_zero;
use imgproxy_imagetype::{Type, detect};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::task::spawn_blocking;

use crate::ImageData;
use crate::image_data::Inner;
use crate::provider::Provider;

/// The type detection reads no more than this.
const DETECTION_LIMIT: u64 = 32 * 1024;

/// The end of the data that was read ahead: the error that stopped the
/// reading, every time, or the end of the file.
struct Tail(Option<asyncbuffer::Error>);

impl Read for Tail {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        self.0.clone().map_or(Ok(0), |err| Err(err.into()))
    }
}

impl ImageData {
    /// Reads `r` in the background: waits only for the data that tells the
    /// format. `data_len` is the expected length of the data, <= 0 if it is
    /// unknown. `r` is dropped when the reading ends, and then each of
    /// `finish_fns` runs once; see [`FinishFn`] for what they must not do.
    /// `desc` annotates the errors from [`ImageData::error`].
    pub async fn from_reader_async<R>(
        r: R,
        data_len: i64,
        ct: &str,
        ext: &str,
        desc: &str,
        finish_fns: Vec<FinishFn>,
    ) -> Result<Self>
    where
        R: AsyncRead + Send + Unpin + 'static,
    {
        Self::from_async_buffer(AsyncBuffer::new(r, data_len, finish_fns), ct, ext, desc).await
    }

    /// The same for an existing buffer. If it fails or the future is dropped,
    /// the buffer gets closed.
    pub async fn from_async_buffer(
        b: AsyncBuffer,
        ct: &str,
        ext: &str,
        desc: &str,
    ) -> Result<Self> {
        let reader = b.reader();
        let (ct, ext) = (ct.to_owned(), ext.to_owned());

        // Its drop closes the buffer, which also wakes up the detection.
        let mut data = Inner::new(
            Provider::AsyncBuffer {
                b: b.clone(),
                desc: desc.to_owned(),
            },
            Type::Unknown,
        );
        data.format = spawn_blocking(move || detect(reader, &ct, &ext)).await??;

        // The type is known, so the buffer can read the rest right away.
        b.release_threshold();

        Ok(data.into())
    }

    /// Reads all of `r` to memory. `data_len` is the expected length of the
    /// data and `max_size` a limit for the memory that is allocated in advance;
    /// <= 0 means unknown and 0 means no limit.
    pub async fn from_reader_sync(
        mut r: impl AsyncRead + Unpin,
        data_len: i64,
        max_size: i64,
        ct: &str,
        ext: &str,
    ) -> Result<Self> {
        let mut data = Vec::new();

        // Go detects the type while it reads. An error matters to the detection
        // only if it needs the data behind it.
        let head = (&mut r).take(DETECTION_LIMIT).read_to_end(&mut data).await;
        let err = head.err().map(asyncbuffer::Error::from);
        let format = detect(Read::chain(&data[..], Tail(err.clone())), ct, ext)?;
        if let Some(err) = err {
            return Err(err.into());
        }

        let grow_len = min_non_zero(data_len, max_size) - data.len() as i64;
        if let Ok(grow_len @ 1..) = usize::try_from(grow_len) {
            // The length comes from the source: a false one must not abort.
            data.try_reserve_exact(grow_len)?;
        }
        r.read_to_end(&mut data).await?;

        Ok(Self::from_bytes_with_format(format, data))
    }
}
