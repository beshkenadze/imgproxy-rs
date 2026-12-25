use std::io::{self, ErrorKind, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use flate2::Compression;
use flate2::write::GzEncoder;
use http::header::{CONTENT_ENCODING, CONTENT_LENGTH, ETAG, HeaderMap, HeaderValue};
use http::{HeaderName, Response};
use imgproxy_base::context::Context;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_fetcher_transport::generichttp::SourceAddressError;
use imgproxy_fetcher_transport::{ContextError, UrlError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::*;

/// A server that answers with `respond(request)`. An empty answer leaves the
/// connection open without a response.
struct Server {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    async fn new(respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let respond = Arc::new(respond);

        let log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                let (log, respond) = (log.clone(), respond.clone());
                tokio::spawn(async move {
                    let req = read_request(&mut conn).await;
                    log.lock().unwrap().push(req.clone());

                    let res = respond(&req);
                    if res.is_empty() {
                        std::future::pending::<()>().await;
                    }
                    conn.write_all(&res).await.unwrap();

                    // `Content-Length: 1000` means that the body never comes.
                    if String::from_utf8_lossy(&res).contains("Content-Length: 1000\r\n") {
                        std::future::pending::<()>().await;
                    }
                });
            }
        });

        Self { addr, requests }
    }

    async fn fixed(res: impl Into<Vec<u8>>) -> Self {
        let res = res.into();
        Self::new(move |_| res.clone()).await
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    /// Returns the values of the header in every request.
    fn header(&self, name: &str) -> Vec<Option<String>> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|req| {
                req.lines()
                    .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                    .map(str::to_owned)
            })
            .collect()
    }
}

async fn read_request(conn: &mut TcpStream) -> String {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        data.push(conn.read_u8().await.unwrap());
    }
    String::from_utf8(data).unwrap()
}

fn path_of(req: &str) -> &str {
    req.split(' ').nth(1).unwrap()
}

fn response(status: u16, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn redirect(status: u16, location: &str) -> Vec<u8> {
    response(status, &format!("Location: {location}\r\n"), "moved")
}

fn config() -> Config {
    let mut config = Config::default();
    config.transport.http.allow_loopback_source_addresses = true;
    config
}

fn request_with(fetcher: &Fetcher, url: &str, headers: &[(&'static str, &str)]) -> Request {
    let headers: HeaderMap = headers
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::from_static(name),
                HeaderValue::from_str(value).unwrap(),
            )
        })
        .collect();

    fetcher
        .build_request(&Context::background(), url, &headers, None)
        .unwrap()
}

async fn request(config: Config, url: &str) -> Request {
    request_with(
        &Fetcher::new(config, &Env::default()).await.unwrap(),
        url,
        &[],
    )
}

async fn fetch_error(config: Config, url: &str) -> Error {
    request(config, url).await.fetch().await.err().unwrap()
}

async fn read(res: Response<Body>) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    res.into_body().read_to_end(&mut data).await?;
    Ok(data)
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn gzip_response(body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

#[tokio::test]
async fn fetch_gzip_response_metadata() {
    let source = b"gzip response body";
    let server = Server::fixed(gzip_response(&gzip(source))).await;

    let res = request(config(), &server.url(""))
        .await
        .fetch()
        .await
        .unwrap();
    assert_eq!(content_length(&res), -1);
    assert!(!res.headers().contains_key(CONTENT_ENCODING));
    assert!(!res.headers().contains_key(CONTENT_LENGTH));
    assert_eq!(read(res).await.unwrap(), source);

    // `send` gives the response as it is, and nobody asked for compression.
    let res = request(config(), &server.url(""))
        .await
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()[CONTENT_ENCODING], "gzip");
    assert_eq!(read(res).await.unwrap(), gzip(source));
    assert_eq!(server.header("Accept-Encoding"), [None, None]);
}

#[tokio::test]
async fn gzip_errors() {
    let mut data = gzip(&[&b"first"[..], &[0; 100_000]].concat());
    data.extend(gzip(b"second"));

    let server = Server::fixed(gzip_response(&data)).await;
    let res = request(config(), &server.url(""))
        .await
        .fetch()
        .await
        .unwrap();
    let body = read(res).await.unwrap();
    assert!(body.starts_with(b"first") && body.ends_with(b"second"));

    let truncated = gzip(
        &(0..100_000u32)
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let server = Server::fixed(gzip_response(&truncated[..truncated.len() / 2])).await;
    let res = request(config(), &server.url(""))
        .await
        .fetch()
        .await
        .unwrap();
    let err = wrap_error(read(res).await.unwrap_err());
    assert!(err.is::<PartialResponseError>(), "{err:?}");
    assert_eq!(err.status_code(), 422);

    let server = Server::fixed(gzip_response(b"this is not a gzip stream")).await;
    let err = wrap_error(fetch_error(config(), &server.url("")).await);
    assert_eq!(err.status_code(), 500, "{err:?}");
}

#[tokio::test]
async fn request_headers() {
    struct Jar;
    impl CookieJar for Jar {
        fn cookies(&self, url: &Url) -> Vec<String> {
            assert_eq!(url.scheme(), "http");
            vec!["a=1".into(), "b=2".into()]
        }
    }

    let server = Server::fixed(response(200, "", "ok")).await;
    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    let mut headers = HeaderMap::new();
    let url = server.url("").replace("http://", "http://user:p%40ss@");
    let token = CancellationToken::new();

    let req = fetcher.build_request(&Context::new(token.clone()), &url, &headers, Some(&Jar));
    req.unwrap().fetch().await.unwrap();

    headers.insert("user-agent", HeaderValue::from_static("custom"));
    headers.insert("host", HeaderValue::from_static("custom.host"));
    headers.insert("cookie", HeaderValue::from_static("c=3"));
    headers.insert("authorization", HeaderValue::from_static("Bearer x"));
    let req = fetcher.build_request(&Context::new(token.clone()), &url, &headers, Some(&Jar));
    req.unwrap().fetch().await.unwrap();

    for (name, values) in [
        ("User-Agent", ["imgproxy/4.0.28", "custom"]),
        ("Host", [&server.addr.to_string(), "custom.host"]),
        ("Cookie", ["a=1; b=2", "c=3"]),
        ("Authorization", ["Basic dXNlcjpwQHNz", "Bearer x"]),
    ] {
        assert_eq!(server.header(name), values.map(|v| Some(v.to_owned())));
    }
}

#[tokio::test]
async fn invalid_requests() {
    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    let build = |url| {
        let token = CancellationToken::new();
        let req = fetcher.build_request(&Context::new(token.clone()), url, &HeaderMap::new(), None);
        req.err().unwrap()
    };

    let err = build("http://[::1");
    assert!(err.is::<RequestError>());
    assert_eq!(
        err.to_string(),
        r#"parse "http://[::1": missing ']' in host"#
    );
    assert_eq!(err.status_code(), 404);
    assert_eq!(err.public_message(), "Source is unreachable");
    assert!(!err.should_report());

    let err = build("ftp://host/image.png");
    assert!(err.is::<RequestSchemeError>());
    assert_eq!(err.to_string(), "unknown scheme: ftp");
    assert_eq!(err.docs_url(), "");

    let err = build("local:///image.png");
    assert_eq!(
        err.to_string(),
        "unknown scheme: local (set IMGPROXY_LOCAL_FILESYSTEM_ROOT to enable)"
    );
    assert_eq!(err.status_code(), 404);
    assert_eq!(
        err.docs_url(),
        "https://docs.imgproxy.net/configuration/options#IMGPROXY_LOCAL_FILESYSTEM_ROOT"
    );
}

#[tokio::test]
async fn response_statuses() {
    let html = "Content-Type: text/html\r\n";

    for (status, headers, body, code, message) in [
        (404, html, "nope", 404, "status: 404; nope"),
        (
            403,
            "Content-Type: image/png\r\n",
            "nope",
            403,
            "status: 403",
        ),
        (500, "", "", 502, "status: 500"),
        (302, "", "", 404, "status: 302"),
        (204, "", "", 404, "status: 204"),
        (
            206,
            "",
            "x",
            404,
            "Partial response with invalid Content-Range header",
        ),
    ] {
        let server = Server::fixed(response(status, headers, body)).await;
        let err = fetch_error(config(), &server.url("")).await;
        assert_eq!(err.to_string(), message);
        assert_eq!(err.status_code(), code, "{status}");
        assert_eq!(err.public_message(), "Source is unreachable");
    }

    let server = Server::fixed(response(500, html, &"x".repeat(5000))).await;
    let err = fetch_error(config(), &server.url("")).await;
    assert_eq!(err.to_string().len(), "status: 500; ".len() + 1024);

    let server = Server::fixed(response(304, "ETag: \"tag\"\r\n", "")).await;
    let err = fetch_error(config(), &server.url("")).await;
    assert_eq!(err.status_code(), 304);
    assert_eq!(err.public_message(), "Not modified");
    let headers = err.downcast_ref::<NotModifiedError>().unwrap().headers();
    assert_eq!(headers[ETAG], "\"tag\"");

    let server = Server::fixed(response(206, "Content-Range: bytes 0-1/2\r\n", "ok")).await;
    let res = request(config(), &server.url(""))
        .await
        .fetch()
        .await
        .unwrap();
    assert_eq!(read(res).await.unwrap(), b"ok");
}

#[tokio::test]
async fn redirects_are_followed() {
    let server = Server::new(|req| match path_of(req) {
        "/start" => redirect(302, "/a/b?x=1"),
        "/a/b?x=1" => redirect(307, "../c"),
        "/c" => response(200, "", "done"),
        path => panic!("{path}"),
    })
    .await;

    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    let headers = [
        ("authorization", "secret"),
        ("content-type", "text/plain"),
        ("host", "custom.host"),
    ];
    let req = request_with(&fetcher, &server.url("/start"), &headers);
    let res = req.fetch().await.unwrap();

    let url = res.extensions().get::<Url>().unwrap();
    assert_eq!(url.to_string(), server.url("/c"));
    assert_eq!(req.url().to_string(), server.url("/start"));
    assert_eq!(read(res).await.unwrap(), b"done");

    let some = |s: &str| Some(s.to_owned());
    assert_eq!(server.header("Authorization"), vec![some("secret"); 3]);
    assert_eq!(server.header("Host"), vec![some("custom.host"); 3]);
    assert_eq!(
        server.header("Content-Type"),
        [some("text/plain"), None, None]
    );
    assert_eq!(
        server.header("Referer"),
        [
            None,
            Some(server.url("/start")),
            Some(server.url("/a/b?x=1"))
        ]
    );
}

#[tokio::test]
async fn too_many_redirects() {
    for (max_redirects, requests) in [(0, 1), (1, 1), (3, 3)] {
        let server = Server::new(|_| redirect(301, "/next")).await;
        let config = Config {
            max_redirects,
            ..config()
        };

        let err = fetch_error(config, &server.url("/")).await;
        assert_eq!(
            err.to_string(),
            format!(r#"Get "/next": stopped after {requests} redirects"#)
        );
        assert!(err.is::<RequestError>());
        assert_eq!(err.status_code(), 404);
        assert_eq!(server.requests.lock().unwrap().len(), requests);
    }
}

/// `127.0.0.1` and `[::ffff:127.0.0.1]` are different hosts on one server.
#[tokio::test]
async fn credentials_do_not_go_to_other_hosts() {
    let other = Server::fixed(response(200, "", "ok")).await;
    let location = format!("http://[::ffff:127.0.0.1]:{}/", other.addr.port());
    let server = Server::fixed(redirect(302, &location)).await;

    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    let headers = [
        ("authorization", "secret"),
        ("cookie", "a=1"),
        ("host", "custom.host"),
        ("x-custom", "value"),
    ];
    let req = request_with(&fetcher, &server.url("/"), &headers);
    req.fetch().await.unwrap();

    assert_eq!(other.header("Authorization"), [None]);
    assert_eq!(other.header("Cookie"), [None]);
    assert_ne!(other.header("Host"), [Some("custom.host".to_owned())]);
    assert_eq!(other.header("X-Custom"), [Some("value".to_owned())]);
}

#[tokio::test]
async fn cookies_of_the_source_are_sent_back() {
    let server = Server::new(|req| {
        if !req.contains("challenge=passed") {
            let cookies = "Set-Cookie: challenge=passed; Path=/\r\n\
                           Set-Cookie: old=new; Path=/\r\n\
                           Set-Cookie: deep=1; Path=/a/b\r\n\
                           Set-Cookie: elsewhere=1; Path=/x\r\n\
                           Location: /a/b/c\r\n";
            return response(302, cookies, "");
        }
        response(200, "", "ok")
    })
    .await;

    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    let headers = [("cookie", "old=1; mine=2")];
    let req = request_with(&fetcher, &server.url("/"), &headers);
    req.fetch().await.unwrap();

    assert_eq!(
        server.header("Cookie"),
        [
            Some("old=1; mine=2".to_owned()),
            Some("mine=2; deep=1; challenge=passed; old=new".to_owned())
        ]
    );
}

/// The server plays the proxy, so it gets the requests to all hosts.
async fn cookies_after_redirect(from: &str, set_cookie: &'static str, to: &'static str) -> String {
    let server = Server::new(move |req| {
        if path_of(req) == to {
            return response(200, "", "ok");
        }
        response(
            302,
            &format!("Set-Cookie: {set_cookie}\r\nLocation: {to}\r\n"),
            "",
        )
    })
    .await;

    let mut config = config();
    config.transport.http.proxy.http_proxy = server.addr.to_string();
    request(config, from).await.fetch().await.unwrap();

    let mut cookies = server.header("Cookie");
    assert_eq!(cookies.len(), 2, "{from} {to}");
    cookies.remove(1).unwrap_or_default()
}

/// The jar has no public suffix list: it shares cookies within the last two
/// labels of the host.
#[tokio::test]
async fn cookies_of_a_redirect_stay_within_two_labels() {
    for (set_cookie, to, expected) in [
        ("s=1; Domain=example; Path=/", "http://b.example/", ""),
        ("s=1; Domain=example; Path=/", "http://a.example/x", "s=1"),
        ("s=1; Domain=a.example", "http://img.a.example/", "s=1"),
    ] {
        let sent = cookies_after_redirect("http://a.example/", set_cookie, to).await;
        assert_eq!(sent, expected, "{set_cookie} {to}");
    }
}

#[tokio::test]
async fn cookie_path_is_the_decoded_path() {
    for (to, expected) in [
        ("http://a.example/public", ""),
        ("http://a.example/account/x", "s=1"),
        ("http://a.example/account%2Fx", "s=1"),
    ] {
        let sent = cookies_after_redirect("http://a.example/account%2Fstart", "s=1", to).await;
        assert_eq!(sent, expected, "{to}");
    }
}

#[tokio::test]
async fn redirect_to_a_disallowed_address() {
    // The first address has to be allowed, so the redirect goes to another range.
    for location in [
        "http://169.254.169.254/latest/meta-data",
        "http://[fe80::1]/",
        "//2852039166/",
    ] {
        let server = Server::fixed(redirect(302, location)).await;
        let err = fetch_error(config(), &server.url("")).await;

        assert!(err.is::<SourceAddressError>(), "{location}: {err:?}");
        assert_eq!(err.status_code(), 404);
        assert_eq!(err.public_message(), "Invalid source URL");
        assert!(err.to_string().starts_with("Link-local source address"));
    }
}

/// The tests of the transport use a stub instead of the system resolver.
#[tokio::test]
#[ignore = "needs a system resolver that knows localhost"]
async fn system_resolver_is_verified() {
    let server = Server::fixed(response(200, "", "ok")).await;
    let url = format!("http://localhost:{}/", server.addr.port());

    let err = fetch_error(Config::default(), &url).await;
    assert!(err.is::<SourceAddressError>(), "{err:?}");
    assert!(server.requests.lock().unwrap().is_empty());

    request(config(), &url).await.fetch().await.unwrap();
}

#[tokio::test]
async fn redirect_to_another_scheme() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("50%#?.txt"), "local file").unwrap();

    let mut config = config();
    config.transport.local.root = dir.path().to_str().unwrap().to_owned();
    config.transport.source_url_query_separator = String::new();

    let res = request(config.clone(), "local:///50%#?.txt")
        .await
        .fetch()
        .await;
    assert_eq!(read(res.unwrap()).await.unwrap(), b"local file");

    let server = Server::fixed(redirect(302, "local:///50%25%23%3F.txt")).await;
    let res = request(config.clone(), &server.url("")).await.fetch().await;
    assert_eq!(read(res.unwrap()).await.unwrap(), b"local file");

    let err = fetch_error(config.clone(), "local:///missing").await;
    assert_eq!(err.to_string(), "status: 404; /missing doesn't exist");

    let server = Server::fixed(redirect(302, "ftp://host/")).await;
    let err = fetch_error(config, &server.url("")).await;
    assert!(err.is::<RequestError>());
    assert_eq!(
        err.to_string(),
        r#"Get "ftp://host/": unsupported protocol scheme "ftp""#
    );
}

#[tokio::test]
async fn connection_errors_are_request_errors() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = format!("http://user:pass@127.0.0.1:{port}/");

    let err = fetch_error(config(), &url).await;
    assert!(err.is::<RequestError>(), "{err:?}");
    assert_eq!(err.status_code(), 404);
    assert!(!err.should_report());
    let prefix = format!(r#"Get "http://user:***@127.0.0.1:{port}/": "#);
    assert!(err.to_string().starts_with(&prefix), "{err}");
}

fn short_timeout() -> Config {
    Config {
        download_timeout: time::Duration::seconds(1),
        ..config()
    }
}

const STALLED_BODY: &str = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc";

fn assert_timeout(err: &Error) {
    assert!(err.is::<RequestTimeoutError>(), "{err:?}");
    assert_eq!(err.status_code(), 504);
    assert_eq!(err.public_message(), "Source is unreachable");
    assert!(!err.should_report());
}

fn assert_canceled(err: &Error) {
    assert!(err.is::<RequestCanceledError>(), "{err:?}");
    assert_eq!(err.status_code(), 499);
    assert_eq!(err.public_message(), "Source is unreachable");
    assert!(!err.should_report());
}

#[tokio::test]
async fn timeout() {
    let server = Server::fixed("").await;
    let err = fetch_error(short_timeout(), &server.url("/")).await;
    assert_timeout(&err);
    let message = format!(
        r#"source request timed out: Get "{}": context deadline exceeded"#,
        server.url("/")
    );
    assert_eq!(err.to_string(), message);

    // The image data wraps the error once more, as in Go.
    let err = wrap_error(err);
    assert_timeout(&err);
    assert_eq!(
        err.to_string(),
        format!("source request timed out: {message}")
    );

    let server = Server::fixed(STALLED_BODY).await;
    let res = request(short_timeout(), &server.url(""))
        .await
        .fetch()
        .await;
    let err = wrap_error(read(res.unwrap()).await.unwrap_err());
    assert_timeout(&err);
    assert_eq!(
        err.to_string(),
        "source request timed out: context deadline exceeded"
    );
}

#[tokio::test]
async fn cancellation() {
    let server = Server::fixed("").await;
    let req = request(config(), &server.url("")).await;
    let (res, ()) = tokio::join!(req.fetch(), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        req.cancel();
    });
    assert_canceled(&res.err().unwrap());

    // The token of the caller, while the body is read.
    let server = Server::fixed(STALLED_BODY).await;
    let token = CancellationToken::new();
    let res = Fetcher::new(config(), &Env::default())
        .await
        .unwrap()
        .build_request(
            &Context::new(token.clone()),
            &server.url(""),
            &HeaderMap::new(),
            None,
        )
        .unwrap()
        .fetch()
        .await
        .unwrap();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        token.cancel();
    });
    assert_canceled(&wrap_error(read(res).await.unwrap_err()));
}

#[tokio::test]
async fn incomplete_response() {
    let server = Server::fixed("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc").await;
    let res = request(config(), &server.url(""))
        .await
        .fetch()
        .await
        .unwrap();
    assert_eq!(content_length(&res), 10);

    let err = wrap_error(read(res).await.unwrap_err());
    assert!(err.is::<PartialResponseError>());
    assert_eq!(err.to_string(), "response is incomplete");
    assert_eq!(err.status_code(), 422);
    assert_eq!(err.public_message(), "Source response is incomplete");
    assert!(!err.should_report());
}

#[test]
fn wrap_error_classes() {
    let url_error = |err: Error| {
        Error::new(UrlError {
            op: "Get",
            url: "http://host/".into(),
            err,
        })
    };
    let timed_out = || Error::new(io::Error::new(ErrorKind::TimedOut, "i/o timeout"));

    assert_timeout(&wrap_error(ContextError::DeadlineExceeded));
    assert_canceled(&wrap_error(io::Error::from(Error::new(
        ContextError::Canceled,
    ))));
    assert_timeout(&wrap_error(url_error(timed_out())));
    assert_timeout(&wrap_error(timed_out()));

    assert!(wrap_error(url_error(Error::text("x"))).is::<RequestError>());

    // An error of the consumer goes through unchanged, also inside of `io::Error`.
    let custom = Error::text("too big").with_status_code(422);
    let err = wrap_error(io::Error::from(custom));
    assert_eq!(
        (err.status_code(), err.to_string().as_str()),
        (422, "too big")
    );

    let err = wrap_error(io::Error::other("disk"));
    assert_eq!(err.status_code(), 500);
    assert!(err.should_report());
}

#[tokio::test]
async fn lost_connection_is_retried() {
    struct Flaky(Mutex<usize>);

    #[async_trait]
    impl RoundTripper for Flaky {
        async fn round_trip(
            &self,
            _: &imgproxy_fetcher_transport::Request,
        ) -> Result<Response<Body>> {
            let mut failures = self.0.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(Error::text("http2: client connection lost"));
            }
            Ok(Response::new(Box::new(&b"ok"[..])))
        }
    }

    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    fetcher.register_protocol("test", Arc::new(Flaky(Mutex::new(3))));
    let res = request_with(&fetcher, "test://host/", &[]).fetch().await;
    assert_eq!(read(res.unwrap()).await.unwrap(), b"ok");

    // The retries stop when the time is over. The error is not wrapped, as in Go.
    let fetcher = Fetcher::new(short_timeout(), &Env::default())
        .await
        .unwrap();
    fetcher.register_protocol("test", Arc::new(Flaky(Mutex::new(usize::MAX))));
    let err = request_with(&fetcher, "test://host/", &[]).fetch().await;
    assert!(err.err().unwrap().is::<UrlError>());
}

#[test]
fn config_from_env() {
    let config = Config::load_from_env(&Env::from_pairs([
        ("IMGPROXY_USER_AGENT", "bot/%current_version"),
        ("IMGPROXY_DOWNLOAD_TIMEOUT", "7"),
        ("IMGPROXY_MAX_REDIRECTS", "3"),
        ("IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES", "true"),
        ("HTTP_PROXY", "proxy:3128"),
    ]))
    .unwrap();

    assert_eq!(config.user_agent, "bot/4.0.28");
    assert_eq!(config.download_timeout, time::Duration::seconds(7));
    assert_eq!(config.max_redirects, 3);
    assert!(config.transport.http.allow_loopback_source_addresses);
    assert_eq!(config.transport.http.proxy.http_proxy, "proxy:3128");
    config.validate().unwrap();

    let default = Config::default;
    for (config, name) in [
        (
            Config {
                user_agent: String::new(),
                ..default()
            },
            "IMGPROXY_USER_AGENT",
        ),
        (
            Config {
                download_timeout: time::Duration::ZERO,
                ..default()
            },
            "IMGPROXY_DOWNLOAD_TIMEOUT",
        ),
        (
            Config {
                max_redirects: -1,
                ..default()
            },
            "IMGPROXY_MAX_REDIRECTS",
        ),
    ] {
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains(name), "{err}");
    }
}

/// Go cancels the download timeout when it cannot build the request.
#[tokio::test]
async fn failed_build_request_leaves_no_timer() {
    let fetcher = Fetcher::new(config(), &Env::default()).await.unwrap();
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let before = tasks();

    let req = fetcher.build_request(
        &Context::background(),
        "unknown://host/image.jpg",
        &HeaderMap::new(),
        None,
    );

    assert!(req.is_err());
    assert_eq!(tasks(), before);
}
