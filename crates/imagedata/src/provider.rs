use std::io::{self, Cursor, Read, Seek, SeekFrom};

use bytes::Bytes;
use imgproxy_asyncbuffer::{self as asyncbuffer, AsyncBuffer};
use imgproxy_base::errctx::{Error, Result};

use crate::errors::wrap_download_error;

/// The size of the pieces in which [`Chunks`] copies the data out of an
/// `AsyncBuffer`: the buffer size of Go's `io.Copy`.
const COPY_SIZE: usize = 32 * 1024;

pub(crate) enum Provider {
    Bytes(Bytes),
    /// `desc` annotates the errors of the source.
    AsyncBuffer {
        b: AsyncBuffer,
        desc: String,
    },
}

impl Provider {
    pub(crate) fn reader(&self) -> Reader {
        Reader(match self {
            Self::Bytes(data) => ReaderKind::Bytes(Cursor::new(data.clone())),
            Self::AsyncBuffer { b, .. } => ReaderKind::AsyncBuffer(b.reader()),
        })
    }

    pub(crate) fn chunks(&self) -> Chunks {
        Chunks(match self {
            Self::Bytes(data) => ChunksKind::Bytes(data.clone()),
            Self::AsyncBuffer { b, .. } => ChunksKind::AsyncBuffer {
                b: b.clone(),
                pos: 0,
            },
        })
    }

    pub(crate) fn size(&self) -> Result<i64> {
        match self {
            Self::Bytes(data) => Ok(data.len() as i64),
            Self::AsyncBuffer { b, .. } => Ok(b.wait()?),
        }
    }

    pub(crate) async fn size_async(&self) -> Result<i64> {
        match self {
            Self::Bytes(data) => Ok(data.len() as i64),
            Self::AsyncBuffer { b, .. } => Ok(b.wait_async().await?),
        }
    }

    pub(crate) fn error(&self) -> Option<Error> {
        match self {
            Self::Bytes(_) => None,
            Self::AsyncBuffer { b, desc } => b.error().map(|err| wrap_download_error(err, desc)),
        }
    }

    pub(crate) fn close(&self) {
        if let Self::AsyncBuffer { b, .. } = self {
            b.close();
        }
    }
}

/// A blocking reader with its own position. If the data is still downloading,
/// it blocks the thread until the data arrives: use it on blocking threads only.
pub struct Reader(ReaderKind);

enum ReaderKind {
    Bytes(Cursor<Bytes>),
    AsyncBuffer(asyncbuffer::Reader),
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            ReaderKind::Bytes(r) => r.read(buf),
            ReaderKind::AsyncBuffer(r) => r.read(buf),
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match &mut self.0 {
            ReaderKind::Bytes(r) => r.seek(pos),
            ReaderKind::AsyncBuffer(r) => r.seek(pos),
        }
    }
}

/// The async counterpart of [`Reader`]: gives the data from the beginning,
/// piece by piece.
pub struct Chunks(ChunksKind);

enum ChunksKind {
    Bytes(Bytes),
    AsyncBuffer { b: AsyncBuffer, pos: i64 },
}

impl Chunks {
    /// Waits for the next piece, `None` at the end of the data. Data in memory
    /// comes as one piece, without a copy.
    pub async fn next(&mut self) -> Result<Option<Bytes>> {
        let chunk = match &mut self.0 {
            ChunksKind::Bytes(data) => std::mem::take(data),
            ChunksKind::AsyncBuffer { b, pos } => {
                let mut chunk = vec![0; COPY_SIZE];
                let n = b.read_at_async(&mut chunk, *pos).await?;
                chunk.truncate(n);
                *pos += n as i64;
                chunk.into()
            }
        };

        Ok((!chunk.is_empty()).then_some(chunk))
    }
}
