//! Runs the assembled application in the test process and talks to it over TCP.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::HOST;
use http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::{BodyExt, Empty};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use imgproxy_app::{Config, Imgproxy};
use imgproxy_base::context::Context;
use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_imagetype::Type;
use imgproxy_server::reuseport::Addr;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(20);
const PNG: &[u8] = include_bytes!("../testdata/test1.png");

/// Hold it in every test that saves JPEG XL or turns that off.
static JXL_SAVE_SUPPORT: Mutex<()> = Mutex::const_new(());

type Vars<'a> = &'a [(&'a str, &'a str)];

struct App {
    addr: SocketAddr,
    stop: CancellationToken,
    running: JoinHandle<Result<()>>,
    root: TempDir,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map_or("", |value| value.to_str().unwrap())
    }
}

impl App {
    /// Starts the application with a local storage that has `test1.png`.
    async fn start(vars: Vars<'_>) -> Self {
        Self::start_env(
            &[("IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES", "true")],
            vars,
        )
        .await
    }

    /// `start` without the variables that it adds for the sources of the tests.
    async fn start_env(defaults: Vars<'_>, vars: Vars<'_>) -> Self {
        imgproxy_vips::init_for_tests();

        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("test1.png"), PNG).unwrap();

        let mut env = Env::from_pairs([
            ("IMGPROXY_BIND", "127.0.0.1:0"),
            (
                "IMGPROXY_LOCAL_FILESYSTEM_ROOT",
                root.path().to_str().unwrap(),
            ),
        ]);
        for (name, value) in defaults.iter().chain(vars) {
            env.insert(*name, *value);
        }

        let stop = CancellationToken::new();
        let ctx = Context::new(stop.clone());
        let config = Config::load_from_env(&env).unwrap();
        let instance = Imgproxy::new(&ctx, config, &env).await.unwrap();

        let (has_started, started) = oneshot::channel();
        let running = tokio::spawn(async move {
            let result = instance.start_server(&ctx, Some(has_started)).await;
            instance.close().await;
            result
        });
        let Addr::Tcp(addr) = started.await.unwrap() else {
            panic!("not a TCP address");
        };

        Self {
            addr,
            stop,
            running,
            root,
        }
    }

    async fn request(&self, method: Method, path: &str, headers: Vars<'_>) -> Reply {
        request(self.addr, method, path, headers).await
    }

    async fn get(&self, path: &str) -> Reply {
        self.request(Method::GET, path, &[]).await
    }
}

async fn request(addr: SocketAddr, method: Method, path: &str, headers: Vars<'_>) -> Reply {
    timeout(LIMIT, async {
        let stream = TcpStream::connect(addr).await.unwrap();
        let (mut sender, conn) = http1::handshake(TokioIo::new(stream)).await.unwrap();
        tokio::spawn(conn);

        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, "imgproxy");
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let res = sender
            .send_request(req.body(Empty::<Bytes>::new()).unwrap())
            .await
            .unwrap();

        let (head, body) = res.into_parts();
        Reply {
            status: head.status,
            headers: head.headers,
            body: body.collect().await.unwrap().to_bytes(),
        }
    })
    .await
    .expect("no response in time")
}

/// A source on the loopback interface. It sends the same response to every
/// request, or never answers if there is none.
struct Source {
    url: String,
    requests: mpsc::UnboundedReceiver<String>,
}

impl Source {
    async fn start(response: Option<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/image.png", listener.local_addr().unwrap());
        let (seen, requests) = mpsc::unbounded_channel();
        let response = response.map(Arc::new);

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let seen = seen.clone();
                let response = response.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        head.push(stream.read_u8().await.unwrap());
                    }
                    let _ = seen.send(String::from_utf8(head).unwrap().to_lowercase());

                    match response {
                        Some(response) => stream.write_all(&response).await.unwrap(),
                        None => std::future::pending().await,
                    }
                });
            }
        });

        Self { url, requests }
    }

    async fn with_response(status: &str, headers: &str, body: &[u8]) -> Self {
        let mut response = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        Self::start(Some(response)).await
    }

    async fn png() -> Self {
        Self::with_response("200 OK", "Content-Type: image/png\r\n", PNG).await
    }

    async fn stalled() -> Self {
        Self::start(None).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn service_pages() {
    let app = App::start(&[("IMGPROXY_HEALTH_CHECK_PATH", "/custom-health")]).await;

    let landing = app.get("/").await;
    assert_eq!(landing.status, 200);
    assert!(landing.header("content-type").starts_with("text/html"));

    for path in ["/health", "/custom-health"] {
        let health = app.get(path).await;
        assert_eq!(health.status, 200);
        assert_eq!(health.body, "imgproxy is running");
    }

    for path in ["/favicon.ico", "/.well-known/security.txt"] {
        assert_eq!(app.get(path).await.status, 404, "{path}");
    }
    assert_eq!(app.request(Method::POST, "/", &[]).await.status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn path_prefix() {
    let app = App::start(&[("IMGPROXY_PATH_PREFIX", "/img")]).await;

    assert_eq!(app.get("/img/health").await.status, 200);
    assert_eq!(app.get("/health").await.status, 404);

    let image = app.get("/img/unsafe/raw:1/plain/local:///test1.png").await;
    assert_eq!(image.status, 200);
    assert_eq!(image.body, PNG);
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_urls() {
    let app = App::start(&[]).await;

    for path in [
        "/unsafe",
        "/unsafe/plain/",
        "/unsafe/rs:wrong:4:4/plain/local:///test1.png",
        "/unsafe/fit/4/4/plain/local:///test1.png",
    ] {
        let reply = app.get(path).await;
        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.body, "Invalid URL", "{path}");
    }
}

/// Go `TestSignatureValidationFailure`. The valid signature goes on to a file
/// that does not exist, so it needs no processing.
#[tokio::test(flavor = "multi_thread")]
async fn signature() {
    const VALID: &str =
        "/My9d3xq_PYpVHsPrCyww0Kh1w5KZeZhIlWhsa4az1TI/rs:fill:4:4/plain/local:///test1.png";

    let app = App::start(&[
        ("IMGPROXY_KEY", "746573742d6b6579"),
        ("IMGPROXY_SALT", "746573742d73616c74"),
    ])
    .await;
    std::fs::remove_file(app.root.path().join("test1.png")).unwrap();

    for path in [
        "/unsafe/rs:fill:4:4/plain/local:///test1.png",
        "/bad-signature/rs:fill:4:4/plain/local:///test1.png",
        "/unsafe/raw:1/plain/local:///test1.png",
    ] {
        assert_eq!(app.get(path).await.status, 403, "{path}");
    }
    assert_eq!(app.get(VALID).await.status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn source_validation() {
    let source = Source::png().await;
    let app = App::start(&[("IMGPROXY_ALLOWED_SOURCES", "local://,http://images.dev/")]).await;

    let allowed = app.get("/unsafe/raw:1/plain/local:///test1.png").await;
    assert_eq!(allowed.status, 200);

    for url in [
        source.url.as_str(),
        "s3://images/lorem/ipsum.jpg",
        "http://images.dev@other.dev/a.jpg",
        "local:///../test1.png",
    ] {
        let reply = app.get(&format!("/unsafe/raw:1/plain/{url}")).await;
        assert_eq!(reply.status, 404, "{url}");
        assert_eq!(reply.body, "Invalid source URL", "{url}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_source_is_denied_by_default() {
    let mut source = Source::png().await;
    let app = App::start_env(&[], &[]).await;

    for options in ["raw:1", "rs:fill:4:4"] {
        let reply = app
            .get(&format!("/unsafe/{options}/plain/{}", source.url))
            .await;
        assert_eq!(reply.status, 404);
        assert_eq!(reply.body, "Invalid source URL");
    }
    assert!(source.requests.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn security_options() {
    const PATH: &str = "/unsafe/raw:1/max_src_resolution:10/plain/local:///test1.png";

    let app = App::start(&[]).await;
    assert_eq!(app.get(PATH).await.status, 403);

    let app = App::start(&[("IMGPROXY_ALLOW_SECURITY_OPTIONS", "true")]).await;
    assert_eq!(app.get(PATH).await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn secret_and_cors() {
    const PATH: &str = "/unsafe/raw:1/plain/local:///test1.png";

    let app = App::start(&[
        ("IMGPROXY_SECRET", "test-secret"),
        ("IMGPROXY_ALLOW_ORIGIN", "https://example.com"),
    ])
    .await;

    let denied = app.get(PATH).await;
    assert_eq!(denied.status, 403);
    assert_eq!(denied.body, "Forbidden");

    let allowed = app
        .request(
            Method::GET,
            PATH,
            &[("Authorization", "Bearer test-secret")],
        )
        .await;
    assert_eq!(allowed.status, 200);

    let options = app.request(Method::OPTIONS, PATH, &[]).await;
    assert_eq!(options.status, 200);
    assert_eq!(options.body, " ");
    let head = app.request(Method::HEAD, PATH, &[]).await;
    assert_eq!(head.status, 200);

    for reply in [denied, allowed, options, head] {
        assert_eq!(
            reply.header("access-control-allow-origin"),
            "https://example.com"
        );
    }

    // The service pages need no secret.
    assert_eq!(app.get("/health").await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_local() {
    let app = App::start(&[]).await;

    let reply = app
        .get("/unsafe/raw:1/fn:cat/plain/local:///test1.png")
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, PNG);
    assert_eq!(reply.header("content-length"), PNG.len().to_string());
    assert!(reply.header("content-disposition").contains("cat"));

    let missing = app.get("/unsafe/raw:1/plain/local:///missing.png").await;
    assert_eq!(missing.status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_loopback() {
    let mut source = Source::png().await;
    let app = App::start(&[]).await;

    let reply = app
        .get(&format!("/unsafe/raw:1/plain/{}", source.url))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, PNG);
    assert_eq!(reply.header("content-type"), "image/png");
    assert!(
        source
            .requests
            .recv()
            .await
            .unwrap()
            .starts_with("get /image.png ")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cannot_save_format() {
    let _jxl = JXL_SAVE_SUPPORT.lock().await;
    let app = App::start(&[]).await;

    imgproxy_vips::disable_save_support(Type::Jxl);
    let reply = app.get("/unsafe/plain/local:///test1.png@jxl").await;
    imgproxy_vips::reset_save_support();

    assert_eq!(reply.status, 422);
}

#[tokio::test(flavor = "multi_thread")]
async fn source_errors() {
    let app = App::start(&[]).await;

    let missing = app
        .get("/unsafe/rs:fill:4:4/plain/local:///missing.png")
        .await;
    assert_eq!(missing.status, 404);

    let source = Source::with_response("404 Not Found", "", b"").await;
    let reply = app.get(&format!("/unsafe/plain/{}", source.url)).await;
    assert_eq!(reply.status, 404);
    assert_eq!(reply.body, "Source is unreachable");

    let source = Source::with_response("200 OK", "", b"not an image").await;
    let reply = app.get(&format!("/unsafe/plain/{}", source.url)).await;
    assert_eq!(reply.status, 422);

    let source = Source::png().await;
    let app = App::start(&[("IMGPROXY_MAX_SRC_FILE_SIZE", "10")]).await;
    let reply = app.get(&format!("/unsafe/plain/{}", source.url)).await;
    assert_eq!(reply.status, 422);
}

/// Go `TestETagDataMatch`.
#[tokio::test(flavor = "multi_thread")]
async fn not_modified() {
    const ETAG: &str = "\"loremipsumdolor\"";

    let mut source =
        Source::with_response("304 Not Modified", &format!("ETag: {ETAG}\r\n"), b"").await;
    let app = App::start(&[("IMGPROXY_USE_ETAG", "true")]).await;

    let reply = app
        .request(
            Method::GET,
            &format!("/unsafe/rs:fill:4:4/plain/{}", source.url),
            &[("If-None-Match", ETAG)],
        )
        .await;

    assert_eq!(reply.status, 304);
    assert_eq!(reply.header("etag"), ETAG);
    assert!(reply.body.is_empty());
    assert!(
        source
            .requests
            .recv()
            .await
            .unwrap()
            .contains(&format!("if-none-match: {ETAG}"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn request_timeout() {
    let source = Source::stalled().await;
    let app = App::start(&[("IMGPROXY_TIMEOUT", "1")]).await;

    let reply = app.get(&format!("/unsafe/plain/{}", source.url)).await;
    assert_eq!(reply.status, 503);
    assert_eq!(reply.body, "Timeout");
}

/// One request holds the only worker and one waits, so there is no place for a
/// third one.
#[tokio::test(flavor = "multi_thread")]
async fn full_queue() {
    let source = Source::stalled().await;
    let app = App::start(&[
        ("IMGPROXY_WORKERS", "1"),
        ("IMGPROXY_REQUESTS_QUEUE_SIZE", "1"),
        ("IMGPROXY_TIMEOUT", "5"),
    ])
    .await;

    let mut requests = JoinSet::new();
    for _ in 0..3 {
        let path = format!("/unsafe/plain/{}", source.url);
        let addr = app.addr;
        requests.spawn(async move { request(addr, Method::GET, &path, &[]).await.status });
    }

    let mut statuses = Vec::new();
    while let Some(status) = requests.join_next().await {
        statuses.push(status.unwrap().as_u16());
    }
    assert_eq!(statuses, [429, 503, 503]);
}

/// The signal cancels the context: the server finishes the active request.
#[tokio::test(flavor = "multi_thread")]
async fn graceful_stop() {
    let mut source = Source::stalled().await;
    let app = App::start(&[("IMGPROXY_TIMEOUT", "2")]).await;

    let path = format!("/unsafe/plain/{}", source.url);
    let addr = app.addr;
    let active = tokio::spawn(async move { request(addr, Method::GET, &path, &[]).await.status });
    source.requests.recv().await.unwrap();

    app.stop.cancel();
    timeout(LIMIT, app.running).await.unwrap().unwrap().unwrap();

    assert_eq!(active.await.unwrap(), 503);
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_static_image_stops_the_start() {
    let env = Env::from_pairs([("IMGPROXY_FALLBACK_IMAGE_DATA", "bm90IGFuIGltYWdl")]);
    let config = Config::load_from_env(&env).unwrap();
    let ctx = Context::new(CancellationToken::new());

    assert!(Imgproxy::new(&ctx, config, &env).await.is_err());
}

#[test]
fn unported_features_stop_the_start() {
    /// The configuration part of `init` and `main`.
    fn load(name: &str, value: &str) -> Result<()> {
        let mut env = Env::from_pairs([(name, value)]);
        imgproxy_env::load(&mut env)?;
        imgproxy_logger::Config::load_from_env(&env)?;
        imgproxy_vips::Config::load_from_env(&env)?;
        Config::load_from_env(&env).map(drop)
    }

    for (name, value) in [
        ("IMGPROXY_ENV_AWS_SECRET_ID", "x"),
        ("IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH", "x"),
        ("IMGPROXY_ENV_GCP_SECRET_ID", "x"),
        ("IMGPROXY_SYSLOG_ENABLE", "true"),
        ("IMGPROXY_PPROF_BIND", ":8088"),
        ("IMGPROXY_USE_S3", "true"),
        ("IMGPROXY_USE_GCS", "true"),
        ("IMGPROXY_USE_ABS", "true"),
        ("IMGPROXY_USE_SWIFT", "true"),
        ("IMGPROXY_PROMETHEUS_BIND", ":8081"),
        ("IMGPROXY_NEW_RELIC_KEY", "x"),
        ("IMGPROXY_DATADOG_ENABLE", "true"),
        ("IMGPROXY_OPEN_TELEMETRY_ENABLE", "true"),
        ("IMGPROXY_CLOUD_WATCH_SERVICE_NAME", "x"),
        ("IMGPROXY_AIRBRAKE_PROJECT_KEY", "x"),
        ("IMGPROXY_BUGSNAG_KEY", "x"),
        ("IMGPROXY_HONEYBADGER_KEY", "x"),
        ("IMGPROXY_SENTRY_DSN", "x"),
    ] {
        let err = load(name, value).expect_err(name);
        assert!(err.to_string().contains(name), "{err}");
    }

    load("IMGPROXY_USE_S3", "false").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn processes_image() {
    let app = App::start(&[("IMGPROXY_ENABLE_DEBUG_HEADERS", "true")]).await;

    let reply = app
        .get("/unsafe/rs:fill:4:5/plain/local:///test1.png@png")
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("content-type"), "image/png");
    assert_eq!(reply.header("content-length"), reply.body.len().to_string());
    assert!(reply.header("content-disposition").contains("test1.png"));
    // The size in the PNG header.
    assert_eq!(reply.body[16..24], [0, 0, 0, 4, 0, 0, 0, 5]);

    assert_eq!(reply.header("x-origin-width"), "10");
    assert_eq!(reply.header("x-origin-height"), "10");
    assert_eq!(reply.header("x-result-width"), "4");
    assert_eq!(reply.header("x-result-height"), "5");
    assert_eq!(
        reply.header("x-origin-content-length"),
        PNG.len().to_string()
    );
}

/// Go `TestErrorSavingToSVG`.
#[tokio::test(flavor = "multi_thread")]
async fn cannot_save_png_to_svg() {
    let app = App::start(&[]).await;

    let reply = app
        .get("/unsafe/rs:fill:4:4/plain/local:///test1.png@svg")
        .await;
    assert_eq!(reply.status, 422);
}

#[tokio::test(flavor = "multi_thread")]
async fn fallback_image() {
    const PATH: &str = "/unsafe/rs:fill:4:4/plain/local:///missing.png";

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fallback.png");
    std::fs::write(&path, PNG).unwrap();
    let fallback = ("IMGPROXY_FALLBACK_IMAGE_PATH", path.to_str().unwrap());

    for (code, status) in [("200", 200), ("0", 404), ("418", 418)] {
        let app = App::start(&[fallback, ("IMGPROXY_FALLBACK_IMAGE_HTTP_CODE", code)]).await;
        let reply = app.get(PATH).await;
        assert_eq!(reply.status, status);
        assert_eq!(reply.header("content-type"), "image/png");
    }
}

/// The source breaks in the middle of the body: the error is the one of the
/// download, not the one of the processing.
#[tokio::test(flavor = "multi_thread")]
async fn broken_download() {
    let mut response =
        b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 100000\r\n\r\n".to_vec();
    response.extend_from_slice(&PNG[..PNG.len() / 2]);
    let source = Source::start(Some(response)).await;
    let app = App::start(&[]).await;

    let reply = app
        .get(&format!("/unsafe/rs:fill:4:4/plain/{}", source.url))
        .await;
    assert_ne!(reply.status, 200);
    assert_ne!(reply.status, 500);
}
