use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Response};
use http_body_util::BodyExt;
use imgproxy_base::errctx::Result;
use imgproxy_cookies::{self as cookies, Cookies};
use imgproxy_env::Env;
use imgproxy_fetcher::{self as fetcher, Body, Fetcher, RoundTripper};
use imgproxy_fetcher_transport as transport;
use imgproxy_httpheaders as httpheaders;
use imgproxy_monitoring::Monitoring;
use imgproxy_options::{Options, keys};
use imgproxy_responsewriter::{
    self as responsewriter, CONTENT_SECURITY_POLICY, Factory, PendingResponse, WriteDeadline,
    new_response,
};
use imgproxy_server::{AbortHandler, Context, Error, Request, RouteHandler, route_handler};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::{Config, Handler};

const TEST_URL: &str = "http://example.com";
const PNG: &[u8] = include_bytes!("../testdata/test1.png");
const WAIT: Duration = Duration::from_secs(20);

/// Go `testutil.TestRoundTripper`.
struct TestRoundTripper {
    status: u16,
    headers: HeaderMap,
    body: &'static [u8],
    requests: Mutex<Vec<HeaderMap>>,
    contexts: Mutex<Vec<imgproxy_base::context::Context>>,
}

#[async_trait]
impl RoundTripper for TestRoundTripper {
    async fn round_trip(&self, req: &transport::Request) -> Result<Response<Body>> {
        self.requests.lock().unwrap().push(req.headers.clone());
        self.contexts.lock().unwrap().push(req.ctx.clone());

        let mut res = Response::new(Box::new(self.body) as Body);
        *res.status_mut() = self.status.try_into().unwrap();
        *res.headers_mut() = self.headers.clone();
        res.headers_mut()
            .insert(httpheaders::CONTENT_LENGTH, self.body.len().into());
        Ok(res)
    }
}

fn header_map(headers: &[(&'static str, &str)]) -> HeaderMap {
    headers
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::try_from(*name).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            )
        })
        .collect()
}

fn origin(status: u16, headers: &[(&'static str, &str)], body: &'static [u8]) -> TestRoundTripper {
    TestRoundTripper {
        status,
        headers: header_map(headers),
        body,
        requests: Mutex::default(),
        contexts: Mutex::default(),
    }
}

fn png_origin() -> TestRoundTripper {
    origin(200, &[(httpheaders::CONTENT_TYPE, "image/png")], PNG)
}

struct TestCase {
    fetcher: Fetcher,
    monitoring: Arc<Monitoring>,
    cookies: cookies::Config,
    rw: responsewriter::Config,
    request_timeout: Duration,
}

impl TestCase {
    async fn new() -> Self {
        let mut config = fetcher::Config::default();
        config.transport.http.allow_loopback_source_addresses = true;
        let monitoring = Monitoring::without_backends(1);

        Self {
            fetcher: Fetcher::new(config, &Env::default()).await.unwrap(),
            monitoring: Arc::new(monitoring),
            cookies: cookies::Config::default(),
            rw: responsewriter::Config::default(),
            request_timeout: WAIT,
        }
    }

    async fn with_origin(origin: &Arc<TestRoundTripper>) -> Self {
        let case = Self::new().await;
        case.fetcher
            .register_protocol("http", Arc::clone(origin) as _);
        case
    }

    fn handler(&self) -> Handler {
        Handler::new(
            self.fetcher.clone(),
            Arc::new(Cookies::new(self.cookies.clone()).unwrap()),
            Arc::clone(&self.monitoring),
            Config::default(),
            &Env::default(),
        )
        .unwrap()
    }

    /// Runs the handler in a task, as the server does.
    fn start(
        &self,
        url: &str,
        headers: &[(&'static str, &str)],
        o: Options,
    ) -> (
        JoinHandle<Result<(), Error>>,
        PendingResponse,
        CancellationToken,
    ) {
        let mut head = http::Request::get("/").body(()).unwrap();
        *head.headers_mut() = header_map(headers);

        let disconnected = CancellationToken::new();
        let ctx = Context::new(disconnected.clone()).start_request_timer(self.request_timeout);
        let req = Request::new(head, "127.0.0.1:1234".to_owned(), ctx).unwrap();
        let (rw, response) =
            new_response(&Method::GET, WriteDeadline::default(), disconnected.clone());
        let mut rw = Factory::new(&self.rw, &Env::default())
            .unwrap()
            .new_writer(rw);

        // The router ends the context like this.
        let timer = req.context().clone();
        let request_timeout = self.request_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(request_timeout).await;
            timer.err();
        });

        let handler = self.handler();
        let url = url.to_owned();
        let task = tokio::spawn(async move {
            handler
                .execute(&req, &url, "test-req-id", &o, &mut rw)
                .await?;
            rw.http_response_writer().finish().await;
            Ok(())
        });
        (task, response, disconnected)
    }

    async fn execute(
        &self,
        url: &str,
        headers: &[(&'static str, &str)],
        o: Options,
    ) -> Response<Bytes> {
        let (task, response, _) = self.start(url, headers, o);

        let (head, body) = response.await.unwrap().into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        task.await.unwrap().unwrap();
        assert_eq!(self.monitoring.stats().images_in_progress(), 0.0);
        Response::from_parts(head, body)
    }
}

fn header<'a>(res: &'a Response<Bytes>, name: &str) -> &'a str {
    res.headers()
        .get(name)
        .map_or("", |value| value.to_str().unwrap())
}

/// Checks that the handler was stopped by `abort_handler`.
async fn assert_aborted(task: JoinHandle<Result<(), Error>>) {
    let err = tokio::time::timeout(WAIT, task).await.unwrap().unwrap_err();
    assert!(err.into_panic().is::<AbortHandler>());
}

struct Source {
    request: oneshot::Receiver<String>,
    connection: JoinHandle<()>,
}

impl Source {
    async fn request(&mut self) -> String {
        let request = tokio::time::timeout(WAIT, &mut self.request).await;
        request.unwrap().unwrap()
    }

    async fn closed(self) {
        let connection = tokio::time::timeout(WAIT, self.connection).await;
        connection.unwrap().unwrap();
    }
}

/// A real source: sends `response` and then keeps the connection open until
/// the client closes it, or closes it at once. Gives the request at once and
/// ends with the connection.
async fn tcp_origin(response: Vec<u8>, keep_open: bool) -> (String, Source) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/test.png", listener.local_addr().unwrap());

    let (request_tx, request_rx) = oneshot::channel();
    let connection = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(conn.read_u8().await.unwrap());
        }
        let _ = request_tx.send(String::from_utf8(request).unwrap());

        conn.write_all(&response).await.unwrap();
        if keep_open {
            // An error means a closed connection, too.
            let _ = conn.read(&mut [0]).await;
        }
    });

    let source = Source {
        request: request_rx,
        connection,
    };
    (url, source)
}

fn partial_png_response() -> Vec<u8> {
    let mut response =
        b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 10000\r\n\r\n".to_vec();
    response.extend([7; 5000]);
    response
}

#[tokio::test]
async fn handler_basic_request() {
    let origin = Arc::new(png_origin());
    let res = TestCase::with_origin(&origin)
        .await
        .execute(TEST_URL, &[], Options::new())
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(header(&res, httpheaders::CONTENT_TYPE), "image/png");
    assert_eq!(res.body(), PNG);
}

/// Go `defer r.Cancel()`, which stops the download timeout.
#[tokio::test]
async fn source_request_is_cancelled_at_the_end() {
    let origin = Arc::new(png_origin());
    let res = TestCase::with_origin(&origin)
        .await
        .execute(TEST_URL, &[], Options::new())
        .await;
    assert_eq!(res.status(), 200);

    let contexts = origin.contexts.lock().unwrap();
    assert_eq!(
        contexts[0].err(),
        Some(imgproxy_base::context::ContextError::Canceled)
    );
}

#[tokio::test]
async fn handler_response_headers_passthrough() {
    let origin = Arc::new(origin(
        200,
        &[
            (httpheaders::CONTENT_TYPE, "image/png"),
            (httpheaders::ACCEPT_RANGES, "bytes"),
            (httpheaders::ETAG, "etag"),
            (httpheaders::LAST_MODIFIED, "Wed, 21 Oct 2015 07:28:00 GMT"),
            ("X-Other", "value"),
        ],
        PNG,
    ));
    let res = TestCase::with_origin(&origin)
        .await
        .execute(TEST_URL, &[], Options::new())
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(header(&res, httpheaders::CONTENT_TYPE), "image/png");
    assert_eq!(
        header(&res, httpheaders::CONTENT_LENGTH),
        PNG.len().to_string()
    );
    assert_eq!(header(&res, httpheaders::ACCEPT_RANGES), "bytes");
    assert_eq!(header(&res, httpheaders::ETAG), "etag");
    assert_eq!(
        header(&res, httpheaders::LAST_MODIFIED),
        "Wed, 21 Oct 2015 07:28:00 GMT"
    );
    assert_eq!(header(&res, "X-Other"), "");
}

#[tokio::test]
async fn handler_request_headers_passthrough() {
    const ETAG: &str = "\"test-etag-123\"";

    let origin = Arc::new(origin(200, &[(httpheaders::ETAG, ETAG)], PNG));
    let res = TestCase::with_origin(&origin)
        .await
        .execute(
            TEST_URL,
            &[
                (httpheaders::IF_NONE_MATCH, ETAG),
                (httpheaders::ACCEPT_ENCODING, "gzip"),
                (httpheaders::RANGE, "bytes=*"),
                ("X-Other", "value"),
            ],
            Options::new(),
        )
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(header(&res, httpheaders::ETAG), ETAG);

    let requests = origin.requests.lock().unwrap();
    assert_eq!(requests[0][httpheaders::IF_NONE_MATCH], ETAG);
    assert_eq!(requests[0][httpheaders::ACCEPT_ENCODING], "gzip");
    assert_eq!(requests[0][httpheaders::RANGE], "bytes=*");
    assert!(!requests[0].contains_key("X-Other"));
}

#[tokio::test]
async fn handler_content_disposition() {
    let o = Options::new();
    o.set(keys::FILENAME, "custom_name".to_owned());
    o.set(keys::RETURN_ATTACHMENT, true);

    let origin = Arc::new(png_origin());
    let res = TestCase::with_origin(&origin)
        .await
        .execute(&format!("{TEST_URL}/test.png"), &[], o)
        .await;

    assert_eq!(res.status(), 200);
    let value = header(&res, httpheaders::CONTENT_DISPOSITION);
    assert!(value.contains("custom_name.png"), "{value}");
    assert!(value.contains("attachment"), "{value}");
}

#[tokio::test]
async fn handler_content_disposition_ignores_query() {
    let origin = Arc::new(png_origin());
    let res = TestCase::with_origin(&origin)
        .await
        .execute(
            &format!("{TEST_URL}/test.png?X-Amz-Signature=a/b.jpg"),
            &[],
            Options::new(),
        )
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(
        header(&res, httpheaders::CONTENT_DISPOSITION),
        "inline; filename=\"test.png\""
    );
}

fn after(secs: u64) -> SystemTime {
    SystemTime::now() + Duration::from_secs(secs)
}

fn max_age(res: &Response<Bytes>) -> i64 {
    header(res, httpheaders::CACHE_CONTROL)
        .strip_prefix("max-age=")
        .and_then(|value| value.split(',').next())
        .map_or(0, |value| value.parse().unwrap())
}

#[tokio::test]
async fn handler_cache_control() {
    const DEFAULT_TTL: i64 = 4242;
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;

    struct Case {
        name: &'static str,
        passthrough: bool,
        cache_control: Option<&'static str>,
        /// Seconds from now, as `expires_option`.
        expires: Option<u64>,
        expires_option: Option<u64>,
        max_age: i64,
    }

    for case in [
        Case {
            name: "Passthrough",
            passthrough: true,
            cache_control: Some("max-age=3600, public"),
            expires: None,
            expires_option: None,
            max_age: 3600,
        },
        Case {
            name: "ExpiresPassthrough",
            passthrough: true,
            cache_control: None,
            expires: Some(HOUR),
            expires_option: None,
            max_age: 3600,
        },
        Case {
            name: "PassthroughDisabled",
            passthrough: false,
            cache_control: Some("max-age=3600, public"),
            expires: None,
            expires_option: None,
            max_age: DEFAULT_TTL,
        },
        Case {
            name: "WithProcessingOptionsExpires",
            passthrough: false,
            cache_control: None,
            expires: None,
            expires_option: Some(HOUR),
            max_age: 3600,
        },
        Case {
            name: "ProcessingOptionsOverridesOrigin",
            passthrough: true,
            cache_control: Some("max-age=7200, public"),
            expires: None,
            expires_option: Some(30 * MINUTE),
            max_age: 1800,
        },
        Case {
            name: "BothHeadersPassthroughEnabled",
            passthrough: true,
            cache_control: Some("max-age=1800, public"),
            expires: Some(HOUR),
            expires_option: None,
            max_age: 1800,
        },
        Case {
            name: "ProcessingOptionsOverridesBothOriginHeaders",
            passthrough: true,
            cache_control: Some("max-age=7200, public"),
            expires: Some(2 * HOUR),
            expires_option: Some(45 * MINUTE),
            max_age: 2700,
        },
        Case {
            name: "NoOriginHeaders",
            passthrough: false,
            cache_control: None,
            expires: None,
            expires_option: None,
            max_age: DEFAULT_TTL,
        },
    ] {
        let mut origin = png_origin();
        if let Some(value) = case.cache_control {
            origin
                .headers
                .extend(header_map(&[(httpheaders::CACHE_CONTROL, value)]));
        }
        if let Some(secs) = case.expires {
            let value = httpdate::fmt_http_date(after(secs));
            origin
                .headers
                .extend(header_map(&[(httpheaders::EXPIRES, &value)]));
        }

        let mut test = TestCase::with_origin(&Arc::new(origin)).await;
        test.rw.cache_control_passthrough = case.passthrough;
        test.rw.default_ttl = DEFAULT_TTL;

        let o = Options::new();
        if let Some(secs) = case.expires_option {
            o.set(keys::EXPIRES, after(secs));
        }

        let name = case.name;
        let res = test.execute(TEST_URL, &[], o).await;
        assert_eq!(res.status(), 200, "{name}");
        assert_eq!(header(&res, httpheaders::EXPIRES), "", "{name}");

        let depends_on_now = case.expires_option.is_some()
            || (case.expires.is_some() && case.cache_control.is_none());
        let tolerance = if depends_on_now { 60 } else { 0 };
        assert!(
            (case.max_age - tolerance..=case.max_age).contains(&max_age(&res)),
            "{name}: {}",
            header(&res, httpheaders::CACHE_CONTROL)
        );
    }
}

#[tokio::test]
async fn handler_security_headers() {
    let res = TestCase::with_origin(&Arc::new(png_origin()))
        .await
        .execute(TEST_URL, &[], Options::new())
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(
        header(&res, httpheaders::CONTENT_SECURITY_POLICY),
        CONTENT_SECURITY_POLICY
    );
}

#[tokio::test]
async fn handler_error_response() {
    let origin = Arc::new(origin(404, &[], b"Not Found"));
    let res = TestCase::with_origin(&origin)
        .await
        .execute(&format!("{TEST_URL}/test.png"), &[], Options::new())
        .await;

    assert_eq!(res.status(), 404);
    assert_eq!(res.body(), "Not Found");
    assert_eq!(header(&res, httpheaders::CONTENT_DISPOSITION), "");
}

#[tokio::test]
async fn handler_cookie_passthrough() {
    for passthrough in [true, false] {
        let origin = Arc::new(png_origin());
        let mut test = TestCase::with_origin(&origin).await;
        test.cookies.cookie_passthrough = passthrough;
        test.cookies.cookie_base_url = TEST_URL.to_owned();

        let headers = [(httpheaders::COOKIE, "test_cookie=test_value")];
        let res = test.execute(TEST_URL, &headers, Options::new()).await;
        assert_eq!(res.status(), 200);

        let requests = origin.requests.lock().unwrap();
        assert_eq!(
            requests[0]
                .get(httpheaders::COOKIE)
                .map(HeaderValue::as_bytes),
            passthrough.then_some(&b"test_cookie=test_value"[..])
        );
    }
}

#[tokio::test]
async fn handler_canonical_header() {
    for set_canonical_header in [true, false] {
        let mut test = TestCase::with_origin(&Arc::new(png_origin())).await;
        test.rw.set_canonical_header = set_canonical_header;

        let res = test.execute(TEST_URL, &[], Options::new()).await;
        assert_eq!(res.status(), 200);

        let expected = if set_canonical_header {
            format!("<{TEST_URL}>; rel=\"canonical\"")
        } else {
            String::new()
        };
        assert_eq!(header(&res, httpheaders::LINK), expected);
    }
}

#[tokio::test]
async fn handler_not_modified_response() {
    let origin = Arc::new(origin(304, &[(httpheaders::ETAG, "etag")], b"Not Modified"));
    let res = TestCase::with_origin(&origin)
        .await
        .execute(TEST_URL, &[], Options::new())
        .await;

    assert_eq!(res.status(), 304);
    assert_eq!(header(&res, httpheaders::ETAG), "etag");
    assert_eq!(res.body(), "");
}

#[tokio::test]
async fn partial_content_from_a_real_source() {
    let (url, mut source) = tcp_origin(
        b"HTTP/1.1 206 Partial Content\r\nContent-Type: image/png\r\n\
          Content-Range: bytes 2-5/10\r\nContent-Length: 4\r\n\r\n2345"
            .to_vec(),
        true,
    )
    .await;
    let res = TestCase::new()
        .await
        .execute(&url, &[(httpheaders::RANGE, "bytes=2-5")], Options::new())
        .await;

    assert_eq!(res.status(), 206);
    assert_eq!(header(&res, httpheaders::CONTENT_RANGE), "bytes 2-5/10");
    assert_eq!(header(&res, httpheaders::CONTENT_LENGTH), "4");
    assert_eq!(res.body(), "2345");

    let request = source.request().await;
    assert!(request.to_lowercase().contains("range: bytes=2-5\r\n"));
}

#[tokio::test]
async fn known_length_across_multiple_stream_buffers() {
    let data: Vec<u8> = (0..=250).cycle().take(2 * 65536 + 37).collect();
    let mut response =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", data.len()).into_bytes();
    response.extend_from_slice(&data);
    let (url, _source) = tcp_origin(response, true).await;
    let res = TestCase::new()
        .await
        .execute(&url, &[], Options::new())
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(
        header(&res, httpheaders::CONTENT_LENGTH),
        data.len().to_string()
    );
    assert_eq!(res.body().as_ref(), data);
}

#[tokio::test]
async fn unknown_length_has_no_content_length() {
    let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
    response.extend([7; 5000]);
    let (url, _source) = tcp_origin(response, false).await;
    let res = TestCase::new()
        .await
        .execute(&url, &[], Options::new())
        .await;

    assert_eq!(res.status(), 200);
    assert_eq!(header(&res, httpheaders::CONTENT_LENGTH), "");
    // The source sent no type, so the server sniffs one, as Go's does.
    assert_eq!(
        header(&res, httpheaders::CONTENT_TYPE),
        "application/octet-stream"
    );
    assert_eq!(res.body().len(), 5000);
}

#[tokio::test]
async fn source_error_in_the_body_aborts_the_response() {
    let (url, _source) = tcp_origin(partial_png_response(), false).await;
    let test = TestCase::new().await;
    let (task, response, _) = test.start(&url, &[], Options::new());

    let response = response.await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()[httpheaders::CONTENT_LENGTH], "10000");
    assert!(response.into_body().collect().await.is_err());

    assert_aborted(task).await;
    assert_eq!(test.monitoring.stats().images_in_progress(), 0.0);
}

#[tokio::test]
async fn client_disconnect_cancels_the_source_request() {
    let (url, source) = tcp_origin(partial_png_response(), true).await;
    let test = TestCase::new().await;
    let (task, response, _) = test.start(&url, &[], Options::new());

    let response = response.await.unwrap();
    assert_eq!(test.monitoring.stats().images_in_progress(), 1.0);
    drop(response);

    assert_aborted(task).await;
    // The source sees that its connection is closed.
    source.closed().await;
    assert_eq!(test.monitoring.stats().images_in_progress(), 0.0);
}

#[tokio::test]
async fn disconnect_before_the_response_is_a_timeout_error() {
    let (url, mut source) = tcp_origin(Vec::new(), true).await;
    let test = TestCase::new().await;
    let (task, _response, disconnected) = test.start(&url, &[], Options::new());

    source.request().await;
    disconnected.cancel();

    let err = task.await.unwrap().unwrap_err();
    assert_eq!(err.category, "timeout");
    assert_eq!(err.err.status_code(), 499);
    source.closed().await;
}

/// The request timeout, unlike a disconnect, gives 504.
#[tokio::test]
async fn request_timeout_before_the_response() {
    let (url, source) = tcp_origin(Vec::new(), true).await;
    let mut test = TestCase::new().await;
    test.request_timeout = Duration::from_millis(100);
    let (task, _response, _) = test.start(&url, &[], Options::new());

    let err = task.await.unwrap().unwrap_err();
    assert_eq!(err.category, "timeout");
    assert_eq!(err.err.status_code(), 504);
    assert_eq!(
        err.err.to_string(),
        format!("source request timed out: Get {url:?}: context deadline exceeded")
    );
    drop(source);
}

#[tokio::test]
async fn request_errors_have_the_streaming_category() {
    for url in ["unknown://example.com/a.png", "http://127.0.0.1:1/a.png"] {
        let (task, _response, _) = TestCase::new().await.start(url, &[], Options::new());

        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.category, "streaming", "{url}");
        assert_eq!(err.err.status_code(), 404, "{url}");
    }
}

/// How the processing handler calls this one: the future has to be `Send`.
#[tokio::test]
async fn works_in_a_route_handler() {
    let handler = Arc::new(TestCase::new().await.handler());
    let _: RouteHandler = route_handler(move |req_id, rw, req| {
        let handler = Arc::clone(&handler);
        Box::pin(async move {
            handler
                .execute(req, TEST_URL, req_id, &Options::new(), rw)
                .await
        })
    });
}
