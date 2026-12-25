//! Port of the Go `bufreader` package: a reader that caches everything it has
//! read, so that image type detection can peek and rewind.

use std::io::{self, ErrorKind, Read};

/// A reader that can show the next bytes without consuming them.
pub trait ReadPeeker: Read {
    /// Returns up to `n` next bytes without advancing the position; fewer than
    /// `n` only when the data ends. At the end of the data it returns an error
    /// of kind [`ErrorKind::UnexpectedEof`] (Go returns `io.EOF`).
    fn peek(&mut self, n: usize) -> io::Result<&[u8]>;
}

/// A buffered reader that caches the data it reads from the inner reader.
pub struct Reader<R> {
    r: R,
    buf: Vec<u8>,
    pos: usize,
    finished: bool,
}

impl<R: Read> Reader<R> {
    pub fn new(r: R) -> Self {
        Self {
            r,
            buf: Vec::new(),
            pos: 0,
            finished: false,
        }
    }

    /// Moves the position back to the beginning of the data.
    pub fn rewind(&mut self) {
        self.pos = 0;
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Makes the buffer hold at least `need` bytes, unless the data ends.
    fn fetch(&mut self, need: usize) -> io::Result<()> {
        let have = self.buf.len();
        if self.finished || need <= have {
            return Ok(());
        }

        self.buf.resize(need, 0);
        let result = try_read_full(&mut self.r, &mut self.buf[have..]);

        // Like Go, an error discards the bytes that this call read before it.
        let n = *result.as_ref().unwrap_or(&0);
        self.buf.truncate(have + n);
        result?;

        self.finished = have + n < need;
        Ok(())
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        self.fetch(self.pos + p.len())?;

        let available = &self.buf[self.pos..];
        let n = available.len().min(p.len());
        p[..n].copy_from_slice(&available[..n]);
        self.pos += n;
        Ok(n)
    }
}

impl<R: Read> ReadPeeker for Reader<R> {
    fn peek(&mut self, n: usize) -> io::Result<&[u8]> {
        self.fetch(self.pos + n)?;

        let available = &self.buf[self.pos..];
        if available.is_empty() {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "EOF"));
        }
        Ok(&available[..available.len().min(n)])
    }
}

/// Go `ioutil.TryReadFull`: fills `b`, and returns fewer bytes only when the
/// data ends.
fn try_read_full(r: &mut impl Read, b: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < b.len() {
        match r.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(nn) => n += nn,
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read() {
        let mut br = Reader::new(&b"hello world"[..]);

        let mut p1 = [0; 5];
        assert_eq!(br.read(&mut p1).unwrap(), 5);
        assert_eq!(&p1, b"hello");

        let mut p2 = [0; 6];
        assert_eq!(br.read(&mut p2).unwrap(), 6);
        assert_eq!(&p2, b" world");

        assert_eq!(br.pos(), 11);
    }

    #[test]
    fn eof() {
        let mut br = Reader::new(&b"hello"[..]);

        let mut p = [0; 5];
        assert_eq!(br.read(&mut p).unwrap(), 5);
        assert_eq!(&p, b"hello");

        assert_eq!(br.read(&mut p).unwrap(), 0);
        assert_eq!(br.peek(5).unwrap_err().kind(), ErrorKind::UnexpectedEof);
    }

    #[test]
    fn eof_when_data_exhausted() {
        let mut br = Reader::new(&b"hello"[..]);

        let mut p = [0; 10];
        assert_eq!(br.read(&mut p).unwrap(), 5);
        assert_eq!(&p[..5], b"hello");

        br.rewind();

        p.fill(0);
        assert_eq!(br.read(&mut p).unwrap(), 5);
        assert_eq!(&p[..5], b"hello");
    }

    #[test]
    fn peek() {
        let mut br = Reader::new(&b"hello world"[..]);

        assert_eq!(br.peek(5).unwrap(), b"hello");
        assert_eq!(br.pos(), 0);

        let mut p = [0; 5];
        assert_eq!(br.read(&mut p).unwrap(), 5);
        assert_eq!(&p, b"hello");
        assert_eq!(br.pos(), 5);

        assert_eq!(br.peek(7).unwrap(), b" world");
        assert_eq!(br.pos(), 5);
    }

    /// Returns one byte per call, then fails.
    struct FailingReader(&'static [u8]);

    impl Read for FailingReader {
        fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
            let Some((first, rest)) = self.0.split_first() else {
                return Err(io::Error::other("boom"));
            };
            p[0] = *first;
            self.0 = rest;
            Ok(1)
        }
    }

    #[test]
    fn source_error_keeps_the_data_read_before() {
        let mut br = Reader::new(FailingReader(b"hello"));

        assert_eq!(br.peek(4).unwrap(), b"hell");
        assert_eq!(br.peek(6).unwrap_err().to_string(), "boom");
        assert_eq!(br.peek(4).unwrap(), b"hell");
    }
}
