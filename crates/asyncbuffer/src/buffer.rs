use std::io;
use std::mem;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use tokio::io::{AsyncRead, AsyncReadExt};

use crate::cond::Cond;
use crate::latch::Latch;
use crate::{Error, Reader};

/// The size of each chunk in bytes. Every chunk except the last one is full.
pub const CHUNK_SIZE: usize = 4096;

/// The amount of data that is always read to memory. Data beyond the threshold
/// is read only if accessed.
pub const PAUSE_THRESHOLD: i64 = 32768;

/// Called once when the buffer has finished reading or was closed. It must not
/// close the buffer or drop its last user: like in Go, that is a deadlock.
pub type FinishFn = Box<dyn FnOnce() + Send>;

/// Reads a source in the background and gives synchronous access to the data.
///
/// A clone refers to the same buffer. The buffer closes when the last clone
/// and the last [`Reader`] are dropped, or earlier on [`AsyncBuffer::close`].
#[derive(Clone)]
pub struct AsyncBuffer {
    handle: Arc<Handle>,
}

/// Separates the users of the buffer from the filling task: the task holds
/// only [`Shared`], so it cannot keep an abandoned buffer open.
struct Handle(Arc<Shared>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct Shared {
    /// Expected length of the data, <= 0 means unknown.
    data_len: i64,
    state: RwLock<State>,
    /// Ticks on each new chunk; closed when the buffer is finished or closed.
    chunk_cond: Cond,
    /// Until it is released, the filling task stops at [`PAUSE_THRESHOLD`].
    paused: Latch,
    /// Interrupts the filling task.
    closed: Latch,
    finish_fns: Mutex<Vec<FinishFn>>,
}

#[derive(Default)]
struct State {
    chunks: Vec<Vec<u8>>,
    bytes_read: i64,
    err: Option<Error>,
    finished: bool,
    closed: bool,
}

impl AsyncBuffer {
    /// Starts a tokio task that reads `r` and drops it at the end.
    /// `data_len` is the expected length of the data, <= 0 means unknown.
    ///
    /// # Panics
    ///
    /// Panics outside of a tokio runtime context.
    pub fn new<R>(r: R, data_len: i64, finish_fns: Vec<FinishFn>) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
    {
        let shared = Shared::new(data_len, finish_fns);
        tokio::spawn(read_chunks(FinishGuard::new(&shared, r)));
        Self::from_shared(shared)
    }

    /// Reads all data of `r` before it returns, without a background task.
    pub async fn new_read_full<R>(
        r: R,
        data_len: i64,
        finish_fns: Vec<FinishFn>,
    ) -> Result<Self, Error>
    where
        R: AsyncRead + Unpin,
    {
        let shared = Shared::new(data_len, finish_fns);
        shared.paused.release();
        read_chunks(FinishGuard::new(&shared, r)).await;

        let ab = Self::from_shared(shared);
        match ab.error() {
            Some(err) => Err(err),
            None => Ok(ab),
        }
    }

    fn from_shared(shared: Arc<Shared>) -> Self {
        Self {
            handle: Arc::new(Handle(shared)),
        }
    }

    fn shared(&self) -> &Shared {
        &self.handle.0
    }

    /// Blocks until the byte at `off` can be read. Returns `false` if the data
    /// ends before it (Go returns `io.EOF`).
    pub fn wait_for(&self, off: i64) -> Result<bool, Error> {
        let shared = self.shared();
        shared.unpause_for(off);
        shared.block_until(|state| state.offset_available(off))
    }

    /// The async form of [`wait_for`](Self::wait_for).
    pub async fn wait_for_async(&self, off: i64) -> Result<bool, Error> {
        let shared = self.shared();
        shared.unpause_for(off);
        shared.until(|state| state.offset_available(off)).await
    }

    /// Blocks until all data is read and returns its length.
    pub fn wait(&self) -> Result<i64, Error> {
        let shared = self.shared();
        shared.paused.release();
        shared.block_until(State::total_len)
    }

    /// The async form of [`wait`](Self::wait).
    pub async fn wait_async(&self) -> Result<i64, Error> {
        let shared = self.shared();
        shared.paused.release();
        shared.until(State::total_len).await
    }

    /// Lets the buffer read beyond the pause threshold right away.
    pub fn release_threshold(&self) {
        self.shared().paused.release();
    }

    /// The error that occurred during reading, even if no reader has reached
    /// it yet.
    pub fn error(&self) -> Option<Error> {
        self.shared().state.read().unwrap().err.clone()
    }

    /// The length of the data that has been read so far.
    pub fn bytes_read(&self) -> i64 {
        self.shared().state.read().unwrap().bytes_read
    }

    pub(crate) fn data_len(&self) -> i64 {
        self.shared().data_len
    }

    /// Closes the buffer, frees the data, stops reading the source and wakes
    /// all waiters: they get the stored error or [`Error::Closed`].
    /// It is idempotent.
    pub fn close(&self) {
        self.shared().close();
    }

    /// Returns a new blocking reader at the beginning of the data.
    pub fn reader(&self) -> Reader {
        Reader::new(self.clone())
    }

    /// Reads the data at `off`. Blocks until at least one byte is available,
    /// then returns what has arrived, which may be less than `p.len()`.
    /// Returns 0 at the end of the data.
    pub fn read_at(&self, p: &mut [u8], off: i64) -> Result<usize, Error> {
        self.prepare_read(p, off)?;
        if !self.wait_for(off)? {
            return Ok(0);
        }
        self.shared().state.read().unwrap().copy_to(p, off)
    }

    /// The async form of [`read_at`](Self::read_at).
    pub async fn read_at_async(&self, p: &mut [u8], off: i64) -> Result<usize, Error> {
        self.prepare_read(p, off)?;
        if !self.wait_for_async(off).await? {
            return Ok(0);
        }
        self.shared().state.read().unwrap().copy_to(p, off)
    }

    fn prepare_read(&self, p: &[u8], off: i64) -> Result<(), Error> {
        if off < 0 {
            return Err(Error::NegativeOffset);
        }
        if off.saturating_add(p.len() as i64) > PAUSE_THRESHOLD {
            self.release_threshold();
        }
        Ok(())
    }
}

impl Shared {
    fn new(data_len: i64, finish_fns: Vec<FinishFn>) -> Arc<Self> {
        Arc::new(Self {
            data_len,
            state: RwLock::default(),
            chunk_cond: Cond::default(),
            paused: Latch::new(),
            closed: Latch::new(),
            finish_fns: Mutex::new(finish_fns),
        })
    }

    fn unpause_for(&self, off: i64) {
        if off >= PAUSE_THRESHOLD {
            self.paused.release();
        }
    }

    /// Blocks until `check` returns a value. `check` must return one when the
    /// buffer is finished or closed: the cond does not block after that.
    fn block_until<T>(&self, check: impl Fn(&State) -> Option<T>) -> T {
        let mut cursor = self.chunk_cond.cursor();
        loop {
            if let Some(value) = check(&self.state.read().unwrap()) {
                return value;
            }
            cursor = self.chunk_cond.wait(cursor);
        }
    }

    /// The async form of [`block_until`](Self::block_until).
    async fn until<T>(&self, check: impl Fn(&State) -> Option<T>) -> T {
        let mut cursor = self.chunk_cond.cursor();
        loop {
            if let Some(value) = check(&self.state.read().unwrap()) {
                return value;
            }
            cursor = self.chunk_cond.wait_async(cursor).await;
        }
    }

    fn close(&self) {
        let chunks = {
            let mut state = self.state.write().unwrap();
            state.closed = true;
            mem::take(&mut state.chunks)
        };
        drop(chunks);

        self.closed.release();
        // Go wakes the waiters only when the filling goroutine returns, which
        // depends on the source noticing its cancelled context.
        self.chunk_cond.close();
        self.call_finish_fns();
    }

    /// Runs the finish functions once. The lock is held while they run, so a
    /// concurrent caller returns only after they are done (Go `sync.Once`).
    fn call_finish_fns(&self) {
        // A panic of a finish function poisons the lock, but the list is
        // already empty then.
        let mut finish_fns = self
            .finish_fns
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for finish_fn in mem::take(&mut *finish_fns) {
            finish_fn();
        }
    }

    /// Returns `false` if the buffer is closed.
    fn add_chunk(&self, chunk: Vec<u8>) -> bool {
        {
            let mut state = self.state.write().unwrap();
            if state.closed {
                return false;
            }
            state.bytes_read += chunk.len() as i64;
            state.chunks.push(chunk);
        }
        self.chunk_cond.tick();
        true
    }

    async fn fill(&self, r: impl AsyncRead + Unpin) -> io::Result<()> {
        let limit = if self.data_len > 0 {
            self.data_len as u64
        } else {
            u64::MAX
        };
        let mut r = r.take(limit);
        let mut bytes_read = 0;

        loop {
            if bytes_read >= PAUSE_THRESHOLD {
                self.paused.wait().await;
            }

            let mut chunk = vec![0; CHUNK_SIZE];
            let n = try_read_full(&mut r, &mut chunk).await?;
            if n == 0 {
                return Ok(());
            }
            chunk.truncate(n);
            bytes_read += n as i64;

            if !self.add_chunk(chunk) || n < CHUNK_SIZE {
                return Ok(());
            }
        }
    }
}

impl State {
    fn set_err(&mut self, err: Error) {
        self.err.get_or_insert(err);
    }

    fn check_closed(&self) -> Result<(), Error> {
        if self.closed {
            Err(self.err.clone().unwrap_or(Error::Closed))
        } else {
            Ok(())
        }
    }

    /// `None` means that it is not known yet.
    fn offset_available(&self, off: i64) -> Option<Result<bool, Error>> {
        if let Err(err) = self.check_closed() {
            return Some(Err(err));
        }
        // The data before a source error stays readable.
        if off < self.bytes_read {
            return Some(Ok(true));
        }
        self.finished
            .then(|| self.err.clone().map_or(Ok(false), Err))
    }

    /// `None` means that it is not known yet.
    fn total_len(&self) -> Option<Result<i64, Error>> {
        if let Err(err) = self.check_closed() {
            return Some(Err(err));
        }
        self.finished
            .then(|| self.err.clone().map_or(Ok(self.bytes_read), Err))
    }

    /// Copies the available data at `off`, which must be an available offset
    /// unless the buffer was closed in the meantime.
    fn copy_to(&self, p: &mut [u8], off: i64) -> Result<usize, Error> {
        self.check_closed()?;

        let off = off as usize;
        let mut skip = off % CHUNK_SIZE;
        let mut n = 0;
        for chunk in &self.chunks[off / CHUNK_SIZE..] {
            if n >= p.len() {
                break;
            }
            let src = &chunk[skip..];
            let len = src.len().min(p.len() - n);
            p[n..n + len].copy_from_slice(&src[..len]);
            n += len;
            skip = 0;
        }
        Ok(n)
    }
}

/// Finishes the buffer on drop, so that the waiters wake up even if the source
/// panics or the runtime drops the filling task. It owns the source to drop it
/// between the wake-up and the finish functions.
struct FinishGuard<R> {
    shared: Arc<Shared>,
    source: Option<R>,
    completed: bool,
}

impl<R> FinishGuard<R> {
    fn new(shared: &Arc<Shared>, source: R) -> Self {
        Self {
            shared: shared.clone(),
            source: Some(source),
            completed: false,
        }
    }
}

impl<R> Drop for FinishGuard<R> {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.write().unwrap();
            if !self.completed {
                state.set_err(
                    io::Error::other("asyncbuffer.AsyncBuffer.readChunks: reading was aborted")
                        .into(),
                );
            }
            if state.bytes_read < self.shared.data_len {
                state.set_err(Error::unexpected_eof());
            }
            state.finished = true;
        }
        self.shared.chunk_cond.close();
        drop(self.source.take());
        self.shared.call_finish_fns();
    }
}

/// The caller creates the guard, because the runtime can drop the task before
/// its first poll, when no line of this body has run.
async fn read_chunks<R: AsyncRead + Unpin>(mut guard: FinishGuard<R>) {
    let shared = guard.shared.clone();
    let Some(source) = guard.source.as_mut() else {
        return;
    };

    tokio::select! {
        biased;
        () = shared.closed.wait() => {}
        result = shared.fill(source) => {
            if let Err(err) = result {
                shared.state.write().unwrap().set_err(err.into());
            }
        }
    }

    guard.completed = true;
}

/// Go `ioutil.TryReadFull`: fills `b`, and returns fewer bytes only when the
/// data ends.
async fn try_read_full(r: &mut (impl AsyncRead + Unpin), b: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < b.len() {
        match r.read(&mut b[n..]).await? {
            0 => break,
            nn => n += nn,
        }
    }
    Ok(n)
}
