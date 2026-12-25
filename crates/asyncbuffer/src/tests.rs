use std::future::Future;
use std::io::{self, Cursor, ErrorKind, Read, Seek, SeekFrom};
use std::panic::resume_unwind;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll, ready};
use std::thread;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::runtime::{Builder, Runtime};

use super::*;

const CHUNK: i64 = CHUNK_SIZE as i64;
const HALF_CHUNK: usize = CHUNK_SIZE / 2;
const QUARTER_CHUNK: usize = CHUNK_SIZE / 4;
const THRESHOLD: usize = PAUSE_THRESHOLD as usize;

const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a test watches that something does not happen.
const QUIET: Duration = Duration::from_millis(100);

const CLOSED: &str = "asyncbuffer.AsyncBuffer.ReadAt: attempt to read on closed reader";

/// Runs the filling tasks. It is never dropped, so a stuck task cannot block
/// the end of a test.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    Builder::new_multi_thread()
        .worker_threads(4)
        .enable_time()
        .build()
        .unwrap()
});

/// Runs `f` on a plain thread, outside of the runtime.
fn start<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

/// Runs `f` on a plain thread and fails if it takes longer than [`TIMEOUT`].
pub(crate) fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    let thread = thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(TIMEOUT) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => panic!("timed out"),
        Err(RecvTimeoutError::Disconnected) => resume_unwind(thread.join().unwrap_err()),
    }
}

pub(crate) fn within_async<T>(f: impl Future<Output = T>) -> T {
    RUNTIME
        .block_on(async { tokio::time::timeout(TIMEOUT, f).await })
        .expect("timed out")
}

fn eventually(check: impl Fn() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < deadline, "timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

fn never(check: impl Fn() -> bool) {
    let deadline = Instant::now() + QUIET;
    while Instant::now() < deadline {
        assert!(!check());
        thread::sleep(Duration::from_millis(5));
    }
}

/// Counts the bytes read from it and can fail like the Go `erraticReader`.
struct TestSource {
    data: Cursor<Vec<u8>>,
    count: Arc<AtomicI64>,
    fail_at: Option<i64>,
}

impl TestSource {
    fn new(data: &[u8]) -> Self {
        Self {
            data: Cursor::new(data.to_vec()),
            count: Arc::default(),
            fail_at: None,
        }
    }

    fn failing_at(data: &[u8], fail_at: i64) -> Self {
        Self {
            fail_at: Some(fail_at),
            ..Self::new(data)
        }
    }
}

impl AsyncRead for TestSource {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let end = self.count.load(Ordering::SeqCst) + buf.remaining() as i64;
        if self.fail_at.is_some_and(|fail_at| fail_at < end) {
            return Poll::Ready(Err(io::Error::new(
                ErrorKind::ConnectionReset,
                "simulated read failure",
            )));
        }

        let before = buf.filled().len();
        ready!(Pin::new(&mut self.data).poll_read(cx, buf))?;
        let n = buf.filled().len() - before;
        self.count.fetch_add(n as i64, Ordering::SeqCst);
        Poll::Ready(Ok(()))
    }
}

/// A source that never returns anything and reports when it is dropped.
struct SilentSource(#[allow(dead_code)] mpsc::Sender<()>);

impl AsyncRead for SilentSource {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

/// A source whose drop reports that it has started and then waits for a gate.
struct GatedDropSource {
    data: DuplexStream,
    dropping: mpsc::Sender<()>,
    gate: Receiver<()>,
}

impl AsyncRead for GatedDropSource {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.data).poll_read(cx, buf)
    }
}

impl Drop for GatedDropSource {
    fn drop(&mut self) {
        let _ = self.dropping.send(());
        let _ = self.gate.recv_timeout(TIMEOUT * 2);
    }
}

/// A finish function that reports its start and then waits for a gate.
fn gated_finish_fn() -> (FinishFn, Receiver<()>, mpsc::Sender<()>) {
    let (entered_tx, entered) = mpsc::channel();
    let (gate, gate_rx) = mpsc::channel();
    let finish_fn = move || {
        let _ = entered_tx.send(());
        let _ = gate_rx.recv_timeout(TIMEOUT * 2);
    };
    (Box::new(finish_fn), entered, gate)
}

fn generate_source_data(size: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_u32;
    (0..size)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn new_buffer(r: impl AsyncRead + Send + Unpin + 'static, data_len: i64) -> AsyncBuffer {
    let _guard = RUNTIME.enter();
    AsyncBuffer::new(r, data_len, vec![])
}

fn read_at(ab: &AsyncBuffer, size: usize, off: i64) -> Result<Vec<u8>, Error> {
    let ab = ab.clone();
    within(move || {
        let mut target = vec![0; size];
        let n = ab.read_at(&mut target, off)?;
        target.truncate(n);
        Ok(target)
    })
}

fn wait(ab: &AsyncBuffer) -> Result<i64, Error> {
    let ab = ab.clone();
    within(move || ab.wait())
}

fn write(pipe: &mut DuplexStream, data: &[u8]) {
    within_async(pipe.write_all(data)).unwrap();
}

#[test]
fn read_at_any_offset() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let ab = new_buffer(TestSource::new(&source), -1);
    wait(&ab).unwrap();

    assert_eq!(read_at(&ab, source.len(), 0).unwrap(), source);
    assert_eq!(read_at(&ab, source.len() + 1, 0).unwrap(), source);

    // More than one chunk, with an offset from the beginning and the end
    assert_eq!(
        read_at(&ab, source.len() - HALF_CHUNK, QUARTER_CHUNK as i64).unwrap(),
        source[QUARTER_CHUNK..source.len() - QUARTER_CHUNK]
    );

    // Less than a chunk from the middle
    let off = CHUNK_SIZE + QUARTER_CHUNK;
    assert_eq!(
        read_at(&ab, QUARTER_CHUNK, off as i64).unwrap(),
        source[off..off + QUARTER_CHUNK]
    );

    // From the last half chunk
    let off = CHUNK_SIZE * 4 + QUARTER_CHUNK;
    assert_eq!(
        read_at(&ab, QUARTER_CHUNK, off as i64).unwrap(),
        source[off..]
    );

    // More than available
    assert_eq!(
        read_at(&ab, CHUNK_SIZE * 2, CHUNK * 4).unwrap(),
        source[CHUNK_SIZE * 4..]
    );

    // Beyond the end
    assert_eq!(read_at(&ab, CHUNK_SIZE * 2, CHUNK * 5).unwrap(), []);

    assert!(matches!(read_at(&ab, 1, -1), Err(Error::NegativeOffset)));
}

#[test]
fn read_at_small_buffer() {
    let source = generate_source_data(20);
    let ab = new_buffer(TestSource::new(&source), -1);

    assert_eq!(read_at(&ab, source.len(), 0).unwrap(), source);
    assert_eq!(read_at(&ab, 2, 1).unwrap(), source[1..3]);
    assert_eq!(read_at(&ab, 2, 50).unwrap(), []);
}

#[test]
fn reader() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let size = source.len();
    let ab = new_buffer(TestSource::new(&source), -1);
    assert_eq!(wait(&ab).unwrap(), size as i64);

    within(move || {
        let mut reader = ab.reader();

        let mut two_chunks = vec![0; CHUNK_SIZE * 2];
        assert_eq!(reader.read(&mut two_chunks).unwrap(), CHUNK_SIZE * 2);
        assert_eq!(two_chunks, source[..CHUNK_SIZE * 2]);

        let off = CHUNK_SIZE * 3 + 5;
        let mut small = [0; 10];
        assert_eq!(
            reader.seek(SeekFrom::Start(off as u64)).unwrap(),
            off as u64
        );
        assert_eq!(reader.read(&mut small).unwrap(), 10);
        assert_eq!(small, source[off..off + 10]);

        assert_eq!(reader.seek(SeekFrom::Current(-10)).unwrap(), off as u64);
        assert_eq!(reader.read(&mut small).unwrap(), 10);
        assert_eq!(small, source[off..off + 10]);

        assert_eq!(reader.seek(SeekFrom::End(-10)).unwrap(), size as u64 - 10);
        assert_eq!(reader.read(&mut small).unwrap(), 10);
        assert_eq!(small, source[size - 10..]);

        assert_eq!(
            reader.seek(SeekFrom::Current(1024)).unwrap(),
            size as u64 + 1024
        );
        assert_eq!(reader.read(&mut small).unwrap(), 0);

        let err = reader
            .seek(SeekFrom::Start(0))
            .and_then(|_| reader.seek(SeekFrom::Current(-1)));
        assert_eq!(
            err.unwrap_err().to_string(),
            "asyncbuffer.AsyncBuffer.ReadAt: negative position"
        );
    });
}

#[test]
fn seek_end_with_known_length_does_not_wait() {
    let (tx, _rx) = mpsc::channel();
    let ab = new_buffer(SilentSource(tx), 100);

    assert_eq!(
        within(move || ab.reader().seek(SeekFrom::End(-10))).unwrap(),
        90
    );
}

#[test]
fn blocking() {
    /// Reads on a plain thread and gives the reader back with the result.
    fn read_async(mut reader: Reader, size: usize) -> Receiver<(Reader, io::Result<Vec<u8>>)> {
        start(move || {
            let mut buf = vec![0; size];
            let result = reader.read(&mut buf).map(|n| {
                buf.truncate(n);
                buf
            });
            (reader, result)
        })
    }

    let source = generate_source_data(CHUNK_SIZE);
    let (mut pipe, r) = tokio::io::duplex(CHUNK_SIZE);
    let ab = new_buffer(r, -1);
    let mut reader = ab.reader();

    for _ in 0..3 {
        let pending = read_async(reader, CHUNK_SIZE);
        assert!(
            pending.recv_timeout(QUIET).is_err(),
            "read should block until data is available"
        );

        write(&mut pipe, &source);

        let (r, result) = pending.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(result.unwrap(), source);
        reader = r;
    }

    // A read of more data than available returns the available data
    write(&mut pipe, &source);
    let (reader, result) = read_async(reader, CHUNK_SIZE * 2)
        .recv_timeout(TIMEOUT)
        .unwrap();
    assert_eq!(result.unwrap(), source);

    write(&mut pipe, &source);
    drop(pipe);
    let (reader, result) = read_async(reader, CHUNK_SIZE * 2)
        .recv_timeout(TIMEOUT)
        .unwrap();
    assert_eq!(result.unwrap(), source);

    let (_, result) = read_async(reader, CHUNK_SIZE * 2)
        .recv_timeout(TIMEOUT)
        .unwrap();
    assert_eq!(result.unwrap(), []);
}

#[test]
fn close() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let ab = new_buffer(TestSource::new(&source), -1);
    let mut reader1 = ab.reader();
    let mut reader2 = ab.reader();

    ab.close();

    within(move || {
        let mut b = [0; 10];
        assert_eq!(reader1.read(&mut b).unwrap_err().to_string(), CLOSED);
        assert_eq!(reader2.read(&mut b).unwrap_err().to_string(), CLOSED);

        ab.close();
        assert_eq!(reader2.read(&mut b).unwrap_err().to_string(), CLOSED);
    });
}

#[test]
fn close_releases_waiters_and_the_silent_source() {
    let (tx, source_dropped) = mpsc::channel();
    let ab = new_buffer(SilentSource(tx), -1);

    let mut reader = ab.reader();
    let pending_read = start(move || reader.read(&mut [0; 10]));
    let ab2 = ab.clone();
    let pending_wait = start(move || ab2.wait());
    let ab2 = ab.clone();
    let pending_async = start(move || within_async(ab2.wait_async()));
    assert!(pending_read.recv_timeout(QUIET).is_err());

    ab.close();

    let err = pending_read.recv_timeout(TIMEOUT).unwrap().unwrap_err();
    assert_eq!(err.to_string(), CLOSED);
    for pending in [pending_wait, pending_async] {
        let result = pending.recv_timeout(TIMEOUT).unwrap();
        assert!(matches!(result, Err(Error::Closed)));
    }
    assert_eq!(
        source_dropped.recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn drop_of_the_last_user_closes_the_buffer() {
    let (tx, source_dropped) = mpsc::channel();
    let ab = new_buffer(SilentSource(tx), -1);
    let reader = ab.reader();

    drop(ab);
    assert_eq!(
        source_dropped.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout)
    );

    drop(reader);
    assert_eq!(
        source_dropped.recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn aborted_filling_task_is_an_error() {
    let runtime = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let (tx, _rx) = mpsc::channel();
    let ab = {
        let _guard = runtime.enter();
        AsyncBuffer::new(SilentSource(tx), -1, vec![])
    };

    runtime.shutdown_background();

    assert_eq!(
        wait(&ab).unwrap_err().to_string(),
        "asyncbuffer.AsyncBuffer.readChunks: reading was aborted"
    );
}

#[test]
fn read_at_err_at_some_point() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let ab = new_buffer(TestSource::failing_at(&source, CHUNK * 3 + 5), -1);

    assert_eq!(wait(&ab).unwrap_err().to_string(), "simulated read failure");
    assert_eq!(ab.error().unwrap().to_string(), "simulated read failure");

    // The data before the error is available
    assert_eq!(read_at(&ab, HALF_CHUNK, 0).unwrap(), source[..HALF_CHUNK]);
    assert_eq!(
        read_at(&ab, HALF_CHUNK, HALF_CHUNK as i64).unwrap(),
        source[HALF_CHUNK..CHUNK_SIZE]
    );

    assert_eq!(
        read_at(&ab, HALF_CHUNK, CHUNK * 3).unwrap_err().to_string(),
        "simulated read failure"
    );

    // The blocking reader keeps the kind and the original error
    let mut reader = ab.reader();
    let err = within(move || {
        reader.seek(SeekFrom::Start(CHUNK as u64 * 3)).unwrap();
        reader.read(&mut [0; 1]).unwrap_err()
    });
    assert_eq!(err.kind(), ErrorKind::ConnectionReset);
    assert!(matches!(
        err.get_ref().unwrap().downcast_ref(),
        Some(Error::Source(_))
    ));
}

#[test]
fn read_async() {
    let source = generate_source_data(CHUNK_SIZE * 3);
    let (mut pipe, r) = tokio::io::duplex(CHUNK_SIZE);
    let ab = new_buffer(r, -1);

    // Two chunks are requested, but only the first one is available
    write(&mut pipe, &source[..CHUNK_SIZE]);
    assert_eq!(
        read_at(&ab, CHUNK_SIZE * 2, 0).unwrap(),
        source[..CHUNK_SIZE]
    );

    write(&mut pipe, &source[CHUNK_SIZE..CHUNK_SIZE * 2]);
    let ab2 = ab.clone();
    assert!(within(move || ab2.wait_for(CHUNK + 1)).unwrap());
    assert_eq!(
        read_at(&ab, CHUNK_SIZE * 2, 0).unwrap(),
        source[..CHUNK_SIZE * 2]
    );

    write(&mut pipe, &source[CHUNK_SIZE * 2..]);
    drop(pipe);
    wait(&ab).unwrap();

    // Near the end and at the end
    assert_eq!(
        read_at(&ab, CHUNK_SIZE, CHUNK * 3 - 1).unwrap(),
        source[CHUNK_SIZE * 3 - 1..]
    );
    assert_eq!(read_at(&ab, CHUNK_SIZE, CHUNK * 3).unwrap(), []);
}

#[test]
fn async_forms() {
    let source = generate_source_data(CHUNK_SIZE * 2);
    let (mut pipe, r) = tokio::io::duplex(CHUNK_SIZE);
    let ab = new_buffer(r, -1);

    within_async(async {
        let mut target = vec![0; CHUNK_SIZE * 2];
        let (read, written) = tokio::join!(
            ab.read_at_async(&mut target, 0),
            pipe.write_all(&source[..CHUNK_SIZE])
        );
        written.unwrap();
        assert_eq!(read.unwrap(), CHUNK_SIZE);
        assert_eq!(target[..CHUNK_SIZE], source[..CHUNK_SIZE]);

        let (available, written) = tokio::join!(
            ab.wait_for_async(CHUNK),
            pipe.write_all(&source[CHUNK_SIZE..])
        );
        written.unwrap();
        assert!(available.unwrap());

        let (size, ()) = tokio::join!(ab.wait_async(), async { drop(pipe) });
        assert_eq!(size.unwrap(), CHUNK * 2);

        assert!(!ab.wait_for_async(CHUNK * 2).await.unwrap());
        assert_eq!(ab.read_at_async(&mut target, CHUNK * 2).await.unwrap(), 0);
    });
}

#[test]
fn chunks_are_full_when_the_source_returns_small_pieces() {
    let source = generate_source_data(CHUNK_SIZE * 2 + HALF_CHUNK);
    let (mut pipe, r) = tokio::io::duplex(100);
    let ab = new_buffer(r, -1);

    write(&mut pipe, &source);
    drop(pipe);

    assert_eq!(wait(&ab).unwrap(), source.len() as i64);
    assert_eq!(
        read_at(&ab, CHUNK_SIZE, CHUNK + 7).unwrap(),
        source[CHUNK_SIZE + 7..CHUNK_SIZE * 2 + 7]
    );
}

#[test]
fn with_data_len_and_exact_reader_size() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let size = source.len() as i64;
    let ab = new_buffer(TestSource::new(&source), size);

    assert_eq!(wait(&ab).unwrap(), size);
}

#[test]
fn with_data_len_and_short_reader_size() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let size = source.len() as i64;
    let ab = new_buffer(TestSource::new(&source), size + 100);

    let err = wait(&ab).unwrap_err();
    assert_eq!(err.to_string(), "unexpected EOF");
    assert_eq!(io::Error::from(err).kind(), ErrorKind::UnexpectedEof);
    assert_eq!(ab.bytes_read(), size);
}

#[test]
fn with_data_len_and_longer_reader_size() {
    let source = generate_source_data(CHUNK_SIZE * 4 + HALF_CHUNK);
    let size = source.len() as i64;
    let ab = new_buffer(TestSource::new(&source), size - 100);

    assert_eq!(wait(&ab).unwrap(), size - 100);
}

#[test]
fn read_all_compatibility() {
    let source = include_bytes!("../testdata/test1.jpg");
    let ab = new_buffer(TestSource::new(source), -1);

    let data = within(move || {
        let mut data = vec![];
        ab.reader().read_to_end(&mut data).map(|_| data)
    });
    assert_eq!(data.unwrap(), source);
}

#[test]
fn threshold() {
    let source = TestSource::new(&generate_source_data(THRESHOLD * 3));
    let count = source.count.clone();
    let bytes_read = || count.load(Ordering::SeqCst);
    let ab = new_buffer(source, -1);

    assert_eq!(read_at(&ab, CHUNK_SIZE, 0).unwrap().len(), CHUNK_SIZE);

    // The buffer stops exactly at the threshold
    eventually(|| bytes_read() >= PAUSE_THRESHOLD);
    never(|| bytes_read() > PAUSE_THRESHOLD);

    // A read up to the threshold does not unpause it
    eventually(|| ab.bytes_read() == PAUSE_THRESHOLD);
    assert_eq!(read_at(&ab, THRESHOLD, 0).unwrap().len(), THRESHOLD);
    never(|| bytes_read() > PAUSE_THRESHOLD);

    // A read over the threshold does, but it may return only the data that was
    // available before
    assert!(read_at(&ab, THRESHOLD + 1, 0).unwrap().len() >= THRESHOLD);
    eventually(|| bytes_read() == PAUSE_THRESHOLD * 3);
}

#[test]
fn threshold_instant_beyond_access() {
    let source = TestSource::new(&generate_source_data(THRESHOLD * 3));
    let count = source.count.clone();
    let ab = new_buffer(source, -1);

    let data = read_at(&ab, CHUNK_SIZE, PAUSE_THRESHOLD + 1).unwrap();
    assert!((1..=CHUNK_SIZE).contains(&data.len()));

    eventually(|| count.load(Ordering::SeqCst) == PAUSE_THRESHOLD * 3);
}

#[test]
fn release_threshold() {
    let source = TestSource::new(&generate_source_data(THRESHOLD * 3));
    let count = source.count.clone();
    let ab = new_buffer(source, -1);

    ab.release_threshold();

    eventually(|| count.load(Ordering::SeqCst) == PAUSE_THRESHOLD * 3);
}

#[test]
fn new_read_full() {
    let source = generate_source_data(THRESHOLD * 2);
    let ab = within_async(AsyncBuffer::new_read_full(&source[..], -1, vec![])).unwrap();

    assert_eq!(ab.bytes_read(), PAUSE_THRESHOLD * 2);
    assert_eq!(read_at(&ab, source.len(), 0).unwrap(), source);

    let failing = TestSource::failing_at(&source, CHUNK);
    let err = within_async(AsyncBuffer::new_read_full(failing, -1, vec![])).err();
    assert_eq!(err.unwrap().to_string(), "simulated read failure");
}

#[test]
fn finish_fns_run_once() {
    fn counter() -> (Arc<AtomicUsize>, Vec<FinishFn>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls2 = calls.clone();
        let finish_fn = move || {
            calls2.fetch_add(1, Ordering::SeqCst);
        };
        (calls, vec![Box::new(finish_fn)])
    }

    let _guard = RUNTIME.enter();

    // At the end of the data, not again on close
    let (calls, finish_fns) = counter();
    let ab = AsyncBuffer::new(&b"data"[..], -1, finish_fns);
    eventually(|| calls.load(Ordering::SeqCst) == 1);
    ab.close();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // On close, not again when the filling task ends
    let (calls, finish_fns) = counter();
    let (tx, source_dropped) = mpsc::channel();
    let ab = AsyncBuffer::new(SilentSource(tx), -1, finish_fns);
    ab.close();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        source_dropped.recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
    never(|| calls.load(Ordering::SeqCst) != 1);
}

#[test]
fn finish_wakes_waiters_then_drops_the_source_then_runs_finish_fns() {
    let (dropping_tx, dropping) = mpsc::channel();
    let (gate, gate_rx) = mpsc::channel();
    let (pipe, data) = tokio::io::duplex(1);
    let source = GatedDropSource {
        data,
        dropping: dropping_tx,
        gate: gate_rx,
    };
    let (finish_fn, finish_entered, finish_gate) = gated_finish_fn();
    finish_gate.send(()).unwrap();

    let ab = {
        let _guard = RUNTIME.enter();
        AsyncBuffer::new(source, -1, vec![finish_fn])
    };

    // The waiter must block before the source ends. The source has no data,
    // because the tick of a chunk could wake the waiter as well.
    let ab2 = ab.clone();
    let waiter = start(move || ab2.wait());
    assert!(waiter.recv_timeout(QUIET).is_err());

    drop(pipe);
    dropping.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(waiter.recv_timeout(TIMEOUT).unwrap().unwrap(), 0);
    assert_eq!(
        finish_entered.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout)
    );

    gate.send(()).unwrap();
    finish_entered.recv_timeout(TIMEOUT).unwrap();
}

/// Checks that `close` does not return while a finish function runs.
fn assert_close_waits(ab: &AsyncBuffer, gate: &mpsc::Sender<()>) {
    let ab = ab.clone();
    let closing = start(move || ab.close());
    assert_eq!(closing.recv_timeout(QUIET), Err(RecvTimeoutError::Timeout));

    gate.send(()).unwrap();
    closing.recv_timeout(TIMEOUT).unwrap();
}

#[test]
fn close_waits_for_finish_fns_of_the_filling_task() {
    let (finish_fn, entered, gate) = gated_finish_fn();
    let ab = {
        let _guard = RUNTIME.enter();
        AsyncBuffer::new(&b"data"[..], -1, vec![finish_fn])
    };
    entered.recv_timeout(TIMEOUT).unwrap();

    assert_close_waits(&ab, &gate);
}

#[test]
fn close_waits_for_finish_fns_of_another_close() {
    let (finish_fn, entered, gate) = gated_finish_fn();
    let (tx, _rx) = mpsc::channel();
    let ab = {
        let _guard = RUNTIME.enter();
        AsyncBuffer::new(SilentSource(tx), -1, vec![finish_fn])
    };
    let ab2 = ab.clone();
    let first = start(move || ab2.close());
    entered.recv_timeout(TIMEOUT).unwrap();

    assert_close_waits(&ab, &gate);
    first.recv_timeout(TIMEOUT).unwrap();
}

#[test]
fn close_survives_a_panicking_finish_fn() {
    let (tx, entered) = mpsc::channel();
    let finish_fn = move || {
        let _ = tx.send(());
        panic!("expected panic of a finish function");
    };
    let ab = {
        let _guard = RUNTIME.enter();
        AsyncBuffer::new(&b"data"[..], -1, vec![Box::new(finish_fn)])
    };
    entered.recv_timeout(TIMEOUT).unwrap();

    within(move || ab.close());
}

/// Request handlers run on a work-stealing runtime. This only has to compile.
#[test]
fn async_forms_are_send() {
    fn assert_send(_: impl Send) {}

    let ab = new_buffer(&b"data"[..], -1);
    assert_send(ab.wait_async());
    assert_send(ab.wait_for_async(0));
    assert_send(ab.read_at_async(&mut [0; 1], 0));
    assert_send(AsyncBuffer::new_read_full(&b"data"[..], -1, vec![]));
}
