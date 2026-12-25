use std::io::{self, Read, Write};

use crate::charset::{self, Charset};

const BUFFER_SIZE: usize = 4096;

/// How much a transcoder converts at once.
const PIECE_SIZE: usize = 1024;

pub(crate) enum ReadError {
    Eof,
    Io(io::Error),
}

/// The buffered input of the decoder: Go's `bufio.Reader` plus the transcoding
/// readers that Go stacks on top of it.
///
/// Every encoding declaration adds a transcoder, and a document can have many.
/// They are a flat list here, so that hostile input cannot nest readers deep
/// enough to overflow the stack. Each one converts a small piece at a time,
/// and only when the one above it has nothing left: a conversion can double
/// the size of the text, so doing it ahead would grow exponentially.
pub(crate) struct Reader<'a> {
    inner: Box<dyn Read + 'a>,
    /// `buffers[0]` holds the raw input, `buffers[i + 1]` the output of
    /// `transcoders[i]`. The last one is what the parser reads.
    buffers: Vec<Buffer>,
    transcoders: Vec<charset::Decoder>,
}

#[derive(Default)]
struct Buffer {
    data: Vec<u8>,
    start: usize,
    /// Nothing will be added to `data` any more.
    eof: bool,
}

impl Buffer {
    fn unread(&self) -> &[u8] {
        &self.data[self.start..]
    }

    fn consume(&mut self, n: usize) {
        self.start += n;
    }

    fn append(&mut self, mut data: Vec<u8>) {
        if self.unread().is_empty() {
            self.data = data;
        } else {
            self.data.drain(..self.start);
            self.data.append(&mut data);
        }
        self.start = 0;
    }
}

impl<'a> Reader<'a> {
    pub(crate) fn new(inner: impl Read + 'a) -> Self {
        Self {
            inner: Box::new(inner),
            buffers: vec![Buffer::default()],
            transcoders: Vec::new(),
        }
    }

    /// Decodes the rest of the input, including the buffered bytes, from the
    /// given charset.
    pub(crate) fn transcode_from(&mut self, charset: Charset) {
        self.transcoders.push(charset::Decoder::new(charset));
        self.buffers.push(Buffer::default());
    }

    fn top(&self) -> usize {
        self.buffers.len() - 1
    }

    pub(crate) fn buffered(&self) -> &[u8] {
        self.buffers[self.top()].unread()
    }

    pub(crate) fn consume(&mut self, n: usize) {
        let top = self.top();
        self.buffers[top].consume(n);
    }

    /// Returns the buffered bytes; reads more only if there are none.
    pub(crate) fn fill_buf(&mut self) -> Result<&[u8], ReadError> {
        self.fill_to(1)?;
        Ok(self.buffered())
    }

    /// Returns the next `n` bytes and leaves them in the buffer.
    ///
    /// An error does not lose the bytes that were read before it.
    pub(crate) fn peek(&mut self, n: usize) -> Result<&[u8], ReadError> {
        self.fill_to(n)?;
        Ok(&self.buffered()[..n])
    }

    fn fill_to(&mut self, n: usize) -> Result<(), ReadError> {
        while self.buffered().len() < n {
            self.fill()?;
        }
        Ok(())
    }

    /// Adds at least one byte to the last buffer.
    fn fill(&mut self) -> Result<(), ReadError> {
        let top = self.top();
        let wanted = self.buffered().len() + 1;
        let mut level = top;

        while self.buffers[top].unread().len() < wanted {
            if self.buffers[top].eof {
                return Err(ReadError::Eof);
            }

            if level == 0 {
                let data = self.read_inner()?;
                self.buffers[0].eof = data.is_empty();
                self.buffers[0].append(data);
            } else {
                let source = &mut self.buffers[level - 1];
                if source.unread().is_empty() && !source.eof {
                    level -= 1;
                    continue;
                }

                let piece = source.unread();
                let piece = &piece[..piece.len().min(PIECE_SIZE)];
                let eof = piece.is_empty();
                let data = self.transcoders[level - 1].decode(piece, eof);
                let len = piece.len();
                source.consume(len);
                self.buffers[level].eof = eof;
                self.buffers[level].append(data);
            }

            // Without output, for example after a half of a character, the
            // same level needs more input.
            let buffer = &self.buffers[level];
            if level < top && (buffer.eof || !buffer.unread().is_empty()) {
                level += 1;
            }
        }

        Ok(())
    }

    /// Returns an empty vector at the end of the input.
    fn read_inner(&mut self) -> Result<Vec<u8>, ReadError> {
        let mut chunk = [0; BUFFER_SIZE];
        loop {
            match self.inner.read(&mut chunk) {
                Ok(n) => return Ok(chunk[..n].to_vec()),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(ReadError::Io(err)),
            }
        }
    }

    pub(crate) fn write_to(&mut self, w: &mut (impl Write + ?Sized)) -> io::Result<()> {
        loop {
            w.write_all(self.buffered())?;
            self.consume(self.buffered().len());

            match self.fill() {
                Ok(()) => {}
                Err(ReadError::Eof) => return Ok(()),
                Err(ReadError::Io(err)) => return Err(err),
            }
        }
    }
}
