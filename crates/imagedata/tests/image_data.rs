//! The tests of `image_data_test.go`. `TestRefPanicsOnClosedImageData` and
//! `TestDoubleClosePanics` have no counterpart: a dropped value cannot be used.

use std::io::{self, Read};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use imgproxy_base::context;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_fetcher::{Body, Config, Fetcher, RoundTripper};
use imgproxy_fetcher_transport as transport;
use imgproxy_imagedata::{DownloadOptions, Factory, FileSizeError, ImageData};
use imgproxy_imagetype::{Type, TypeDetectionError, UnknownFormatError};
use imgproxy_meta::Meta;
use imgproxy_monitoring::Monitoring;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::spawn_blocking;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const DATA: &[u8] = include_bytes!("../testdata/test1.jpg");
const LIMIT: Duration = Duration::from_secs(20);

struct Server {
    addr: SocketAddr,
    /// Notified when a client closes the connection of a stalled response.
    disconnected: Arc<Notify>,
}

impl Server {
    /// Answers every request with `response`. If `stall` is set, the connection
    /// stays open after that.
    async fn start(response: Vec<u8>, stall: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let disconnected = Arc::new(Notify::new());

        let notify = disconnected.clone();
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(conn.read_u8().await.unwrap());
                }
                // The client may leave before it gets everything.
                let _ = conn.write_all(&response).await;
                if stall {
                    let _ = conn.read_u8().await;
                    notify.notify_one();
                }
            }
        });

        Self { addr, disconnected }
    }

    async fn new(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Self {
        Self::start(response(status, headers, body.len(), body), false).await
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

fn response(status: u16, headers: &[(&str, &str)], len: usize, body: &[u8]) -> Vec<u8> {
    let mut head =
        format!("HTTP/1.1 {status} Status\r\nConnection: close\r\nContent-Length: {len}\r\n");
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    [head.as_bytes(), b"\r\n", body].concat()
}

async fn factory_with(allow_loopback: bool, monitoring: Option<Arc<Monitoring>>) -> Factory {
    let mut config = Config::default();
    config.transport.http.allow_loopback_source_addresses = allow_loopback;
    Factory::new(
        Fetcher::new(config, &Env::default()).await.unwrap(),
        monitoring,
    )
}

async fn factory() -> Factory {
    factory_with(true, None).await
}

async fn download_with(factory: &Factory, url: &str, limit: i64) -> Result<ImageData> {
    let opts = DownloadOptions {
        max_src_file_size: limit,
        ..Default::default()
    };
    factory
        .download_sync(
            &context::Context::background(),
            &Meta::background(),
            url,
            "Test image",
            opts,
        )
        .await
        .0
}

async fn download(url: &str) -> Result<ImageData> {
    download_with(&factory().await, url, 0).await
}

async fn download_async(cancel: &CancellationToken, url: &str) -> Result<ImageData> {
    factory()
        .await
        .download_async(
            &context::Context::new(cancel.clone()),
            &Meta::background(),
            url,
            "Test image",
            DownloadOptions::default(),
        )
        .await
        .0
}

fn read(data: &ImageData) -> Vec<u8> {
    let mut out = Vec::new();
    data.reader().read_to_end(&mut out).unwrap();
    out
}

async fn read_chunks(data: &ImageData) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunks = data.chunks();
    while let Some(chunk) = chunks.next().await? {
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn assert_test_image(data: &ImageData) {
    assert_eq!(read(data), DATA);
    assert_eq!(data.format(), Type::Jpeg);
    assert_eq!(data.size().unwrap(), DATA.len() as i64);
    assert!(data.error().is_none());
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzEncoder::new(data, flate2::Compression::default())
        .read_to_end(&mut out)
        .unwrap();
    out
}

/// A JPEG signature with more data than the buffer reads before it is asked.
fn large_image() -> Vec<u8> {
    let mut data = DATA.to_vec();
    data.extend((0..200_000u32).map(|i| i as u8));
    data
}

#[tokio::test]
async fn download_status_ok() {
    let server = Server::new(200, &[("Content-Type", "image/jpeg")], DATA).await;
    assert_test_image(&download(&server.url()).await.unwrap());
}

#[tokio::test]
async fn download_status_partial_content() {
    let len = DATA.len();
    for (range, is_ok) in [
        (format!("bytes 0-{}/{len}", len - 1), true),
        (format!("bytes 0-{}/{len}", len - 2), false),
        (format!("bytes 1-{}/{len}", len - 1), false),
        ("bytes 0-0/0".to_owned(), false),
        ("invalid".to_owned(), false),
        (format!("bytes */{len}"), false),
        (format!("bytes 0-{}/*", len - 1), true),
        (format!("bytes 0-{}/*", len - 2), false),
        (format!("bytes 1-{}/*", len - 1), false),
    ] {
        let server = Server::new(206, &[("Content-Range", &range)], DATA).await;
        let result = download(&server.url()).await;

        if is_ok {
            assert_test_image(&result.unwrap());
        } else {
            assert_eq!(result.unwrap_err().status_code(), 404, "{range}");
        }
    }
}

#[tokio::test]
async fn download_error_statuses() {
    for (status, body, expected) in [
        (404, "Not Found", 404),
        (403, "Forbidden", 403),
        (500, "Internal Server Error", 502),
    ] {
        let headers = [("Content-Type", "text/plain")];
        let server = Server::new(status, &headers, body.as_bytes()).await;

        let err = download(&server.url()).await.unwrap_err();
        assert_eq!(err.status_code(), expected);
        assert_eq!(
            err.to_string(),
            format!("can't download Test image: status: {status}; {body}")
        );
    }
}

#[tokio::test]
async fn download_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);

    assert_eq!(download(&url).await.unwrap_err().status_code(), 404);
}

#[tokio::test]
async fn download_invalid_image() {
    let server = Server::new(200, &[("Content-Type", "image/jpeg")], b"invalid").await;

    let err = download(&server.url()).await.unwrap_err();
    assert_eq!(err.status_code(), 422);
    assert!(err.is::<UnknownFormatError>());

    let err = download_async(&CancellationToken::new(), &server.url())
        .await
        .unwrap_err();
    assert_eq!(err.status_code(), 422);
    assert_eq!(
        err.to_string(),
        "can't download Test image: Source image type not supported"
    );
}

#[tokio::test]
async fn download_source_address_not_allowed() {
    let server = Server::new(200, &[], DATA).await;

    let err = download_with(&factory_with(false, None).await, &server.url(), 0)
        .await
        .unwrap_err();
    assert_eq!(err.status_code(), 404);
}

/// Like Go, a download that fails after the response arrived still gives its
/// headers: they go to the response with the fallback image.
#[tokio::test]
async fn download_image_file_too_large() {
    let server = Server::new(200, &[("X-Test", "1")], DATA).await;
    let opts = DownloadOptions {
        max_src_file_size: 1,
        ..Default::default()
    };

    let (cancel, meta) = (context::Context::background(), Meta::background());
    let (result, headers) = factory()
        .await
        .download_sync(&cancel, &meta, &server.url(), "Test image", opts)
        .await;

    let err = result.unwrap_err();
    assert_eq!(err.status_code(), 422);
    assert!(err.is::<FileSizeError>());
    assert_eq!(headers["x-test"], "1");
}

#[tokio::test]
async fn download_at_the_size_limit() {
    let server = Server::new(200, &[], DATA).await;
    let data = download_with(&factory().await, &server.url(), DATA.len() as i64)
        .await
        .unwrap();
    assert_test_image(&data);
}

/// The limit counts the decompressed data, whose length is not known.
#[tokio::test]
async fn download_gzip_too_large() {
    let body = gzip(&large_image());
    let limit = 100_000;
    assert!(body.len() < limit as usize);
    let server = Server::new(200, &[("Content-Encoding", "gzip")], &body).await;

    let err = download_with(&factory().await, &server.url(), limit)
        .await
        .unwrap_err();
    assert!(err.is::<FileSizeError>(), "{err:?}");
    assert_eq!(err.status_code(), 422);

    let opts = DownloadOptions {
        max_src_file_size: limit,
        ..Default::default()
    };
    let (cancel, meta) = (context::Context::background(), Meta::background());
    let data = factory()
        .await
        .download_async(&cancel, &meta, &server.url(), "Test image", opts)
        .await
        .0
        .unwrap();

    let err = data.size_async().await.unwrap_err();
    assert!(err.is::<FileSizeError>(), "{err:?}");
    assert_eq!(err.status_code(), 422);
    assert_eq!(
        data.error().unwrap().to_string(),
        "can't download Test image: Source image file is too big"
    );
}

#[tokio::test]
async fn download_gzip() {
    let server = Server::new(200, &[("Content-Encoding", "gzip")], &gzip(DATA)).await;
    assert_test_image(&download(&server.url()).await.unwrap());
}

#[tokio::test]
async fn download_async_gzip() {
    let server = Server::new(200, &[("Content-Encoding", "gzip")], &gzip(DATA)).await;
    let data = download_async(&CancellationToken::new(), &server.url())
        .await
        .unwrap();

    assert_eq!(data.size_async().await.unwrap(), DATA.len() as i64);
    assert_eq!(read_chunks(&data).await.unwrap(), DATA);
    spawn_blocking(move || assert_test_image(&data))
        .await
        .unwrap();
}

#[tokio::test]
async fn download_async_large() {
    let image = large_image();
    let server = Server::new(200, &[], &image).await;
    let data = download_async(&CancellationToken::new(), &server.url())
        .await
        .unwrap();

    assert_eq!(read_chunks(&data).await.unwrap(), image);
    let blocking = data.clone();
    assert_eq!(
        spawn_blocking(move || read(&blocking)).await.unwrap(),
        image
    );
}

#[tokio::test]
async fn download_async_incomplete() {
    let image = large_image();
    let half = &image[..image.len() / 2];
    let server = Server::start(response(200, &[], image.len(), half), false).await;
    let data = download_async(&CancellationToken::new(), &server.url())
        .await
        .unwrap();

    assert!(data.size_async().await.is_err());
    let err = data.error().unwrap();
    assert_eq!(err.status_code(), 422);
    assert_eq!(
        err.to_string(),
        "can't download Test image: response is incomplete"
    );
}

/// The connection must go away when nobody needs the image any more.
#[tokio::test]
async fn drop_stops_the_download() {
    let image = large_image();
    let server = Server::start(response(200, &[], image.len() + 1, &image), true).await;
    let data = download_async(&CancellationToken::new(), &server.url())
        .await
        .unwrap();
    let mut chunks = data.chunks();

    drop(data);
    assert!(chunks.next().await.is_err());
    timeout(Duration::from_secs(3), server.disconnected.notified())
        .await
        .unwrap();
}

/// The detection waits for more data on a blocking thread, and the drop of
/// the future has to end it.
#[tokio::test]
async fn dropped_download_async_stops_the_detection() {
    let server = Server::start(response(200, &[], 1000, b"\xff"), true).await;

    let url = server.url();
    let cancel = CancellationToken::new();
    let download = download_async(&cancel, &url);
    assert!(timeout(Duration::from_secs(1), download).await.is_err());
    timeout(Duration::from_secs(3), server.disconnected.notified())
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelled_download_async() {
    let image = large_image();
    let server = Server::start(response(200, &[], image.len() + 1, &image), true).await;
    let cancel = CancellationToken::new();
    let data = download_async(&cancel, &server.url()).await.unwrap();

    cancel.cancel();
    assert!(timeout(LIMIT, data.size_async()).await.unwrap().is_err());
    assert_eq!(data.error().unwrap().status_code(), 499);
}

#[tokio::test]
async fn download_with_monitoring() {
    let monitoring = Monitoring::without_backends(1);
    let server = Server::new(200, &[], DATA).await;
    let factory = factory_with(true, Some(Arc::new(monitoring))).await;

    assert_test_image(&download_with(&factory, &server.url(), 0).await.unwrap());
}

#[tokio::test]
async fn download_futures_are_send() {
    let factory = factory().await;
    let url = Server::new(200, &[], DATA).await.url();

    let task = tokio::spawn(async move {
        let (cancel, meta) = (context::Context::background(), Meta::background());
        let opts = DownloadOptions::default;
        let sync = factory.download_sync(&cancel, &meta, &url, "a", opts());
        sync.await.0.unwrap();
        let lazy = factory.download_async(&cancel, &meta, &url, "b", opts());
        lazy.await.0.unwrap();
    });
    task.await.unwrap();
}

/// A source error counts as a detection error only if the detection needs the
/// data behind it.
#[tokio::test]
async fn from_reader_sync_errors() {
    let source = |data: &'static [u8]| ImageData::from_reader_sync(Failing(data), 0, 0, "", "");

    let err = source(b"\xff").await.unwrap_err();
    assert!(err.is::<TypeDetectionError>(), "{err:?}");
    let err = source(DATA).await.unwrap_err();
    assert!(!err.is::<TypeDetectionError>(), "{err:?}");
    assert_eq!(err.to_string(), "boom");
}

/// Gives its data and then an error.
struct Failing(&'static [u8]);

impl AsyncRead for Failing {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.0.is_empty() {
            return Poll::Ready(Err(io::Error::other("boom")));
        }
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

/// A source can claim any length.
#[tokio::test]
async fn from_reader_sync_false_length() {
    let err = ImageData::from_reader_sync(DATA, i64::MAX, 0, "", "")
        .await
        .unwrap_err();
    assert_eq!(err.status_code(), 500);

    let data = ImageData::from_reader_sync(DATA, i64::MAX, 100_000, "", "")
        .await
        .unwrap();
    assert_test_image(&data);
}

#[tokio::test]
async fn from_file() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/test1.jpg");
    assert_test_image(&factory().await.new_from_path(path).await.unwrap());

    let message = async |path: &str| -> String {
        let err: Error = factory().await.new_from_path(path).await.unwrap_err();
        err.to_string()
    };
    assert_eq!(
        message("/missing/a.jpg").await,
        "open /missing/a.jpg: no such file or directory"
    );
    assert_eq!(message("/").await, "read /: is a directory");
}

#[tokio::test]
async fn from_base64() {
    let encoded = STANDARD.encode(DATA);
    assert_test_image(&factory().await.new_from_base64(&encoded).unwrap());
}

fn counter() -> (Arc<AtomicUsize>, impl Fn() + Clone) {
    let count = Arc::new(AtomicUsize::new(0));
    let increment = {
        let count = count.clone();
        move || {
            count.fetch_add(1, Ordering::SeqCst);
        }
    };
    (count, increment)
}

#[test]
fn close_runs_cancel_on_last_ref() {
    let (called, increment) = counter();
    let data = ImageData::from_bytes_with_format(Type::Jpeg, DATA);
    data.add_cancel(increment.clone());
    data.add_cancel(increment);

    let other = data.clone();
    drop(data);
    assert_eq!(called.load(Ordering::SeqCst), 0);

    drop(other);
    assert_eq!(called.load(Ordering::SeqCst), 2);
}

#[test]
fn ref_data_stays_accessible() {
    let data = ImageData::from_bytes_with_format(Type::Jpeg, DATA);
    let other = data.clone();
    drop(data);

    assert_test_image(&other);
}

#[test]
fn concurrent_ref_and_close() {
    let (called, increment) = counter();
    let data = ImageData::from_bytes_with_format(Type::Jpeg, DATA);
    data.add_cancel(increment);

    let threads: Vec<_> = (0..200)
        .map(|_| {
            let data = data.clone();
            thread::spawn(move || drop(data))
        })
        .collect();
    drop(data);
    for thread in threads {
        thread.join().unwrap();
    }

    assert_eq!(called.load(Ordering::SeqCst), 1);
}

/// The memory of the owner is used as it is, and lives as long as its last user.
#[tokio::test]
async fn owner_is_not_copied() {
    struct Owner<F: Fn()>(Vec<u8>, F);

    impl<F: Fn()> AsRef<[u8]> for Owner<F> {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }

    impl<F: Fn()> Drop for Owner<F> {
        fn drop(&mut self) {
            self.1();
        }
    }

    let (dropped, increment) = counter();
    let owner = Owner(DATA.to_vec(), increment);
    let ptr = owner.0.as_ptr();

    let data = ImageData::from_owner_with_format(Type::Jpeg, owner);
    let mut chunks = data.chunks();
    let chunk: Bytes = chunks.next().await.unwrap().unwrap();
    assert_eq!(chunk.as_ptr(), ptr);
    assert_eq!(chunk, DATA);
    assert!(chunks.next().await.unwrap().is_none());

    drop(data);
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    drop(chunk);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn handles_can_cross_threads() {
    fn shared<T: Clone + Send + Sync + 'static>() {}
    fn sent<T: Send + 'static>() {}

    shared::<ImageData>();
    shared::<Factory>();
    sent::<imgproxy_imagedata::Reader>();
    sent::<imgproxy_imagedata::Chunks>();
}

/// A source that remembers the context of its requests.
struct ContextSpy {
    status: u16,
    contexts: Mutex<Vec<context::Context>>,
}

#[async_trait]
impl RoundTripper for ContextSpy {
    async fn round_trip(&self, req: &transport::Request) -> Result<http::Response<Body>> {
        self.contexts.lock().unwrap().push(req.ctx.clone());

        let mut res = http::Response::new(Box::new(DATA) as Body);
        *res.status_mut() = self.status.try_into().unwrap();
        res.headers_mut()
            .insert(http::header::CONTENT_LENGTH, DATA.len().into());
        Ok(res)
    }
}

/// Go cancels the request when a synchronous download ends, whatever its
/// result. That stops the download timeout.
#[tokio::test]
async fn download_sync_cancels_its_request() {
    for (status, limit) in [(200, 0), (404, 0), (200, 1)] {
        let spy = Arc::new(ContextSpy {
            status,
            contexts: Mutex::default(),
        });
        let fetcher = Fetcher::new(Config::default(), &Env::default())
            .await
            .unwrap();
        fetcher.register_protocol("spy", Arc::clone(&spy) as _);
        let factory = Factory::new(fetcher, None);

        let result = download_with(&factory, "spy://host/image.jpg", limit).await;
        assert_eq!(result.is_ok(), status == 200 && limit == 0);

        let contexts = spy.contexts.lock().unwrap();
        assert_eq!(
            contexts[0].err(),
            Some(context::ContextError::Canceled),
            "status {status}, limit {limit}"
        );
    }
}
