use std::io::{self, Read, Seek, SeekFrom};

use crate::{AsyncBuffer, Error};

/// A blocking reader over an [`AsyncBuffer`] with its own position. It keeps
/// the buffer alive and works on any thread, with or without a tokio runtime.
pub struct Reader {
    ab: AsyncBuffer,
    pos: i64,
}

impl Reader {
    pub(crate) fn new(ab: AsyncBuffer) -> Self {
        Self { ab, pos: 0 }
    }
}

impl Read for Reader {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        let n = self.ab.read_at(p, self.pos)?;
        self.pos += n as i64;
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        // Like Go, the arithmetic wraps and a failed seek leaves the negative
        // position in place.
        self.pos = match from {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(offset) => self.pos.wrapping_add(offset),
            SeekFrom::End(offset) => {
                let size = match self.ab.data_len() {
                    len if len > 0 => len,
                    _ => self.ab.wait()?,
                };
                size.wrapping_add(offset)
            }
        };

        u64::try_from(self.pos).map_err(|_| Error::NegativePosition.into())
    }
}
