//! Runs the server and talks to it over TCP.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use imgproxy_base::errctx;
use imgproxy_env::Env;
use imgproxy_errorreport::{self as errorreport, Reporter};
use imgproxy_monitoring::{self as monitoring, Monitoring};
use imgproxy_server::reuseport::Addr;
use imgproxy_server::{Config, Error, Router, Server, abort_handler, route_handler};
use time::ext::NumericalDuration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(20);

fn router(config: Config) -> Router {
    let monitoring = Monitoring::new(&monitoring::Config::default(), 1, &Env::default()).unwrap();
    let reporter = Reporter::new(&errorreport::Config::default(), &Env::default()).unwrap();
    let mut r = Router::new(
        config,
        Arc::new(monitoring),
        Arc::new(reporter),
        &Env::default(),
    )
    .unwrap();

    r.get(
        "/stream",
        route_handler(|_, rw, _| {
            Box::pin(async {
                rw.set_content_type("image/png");
                rw.write_header(200);
                for part in ["a", "b", "c"] {
                    rw.write(part.repeat(3000)).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Ok(())
            })
        }),
        &[Router::with_panic, Router::with_report_error],
    );
    // `/fail/*` ends in the way that the rest of the path tells.
    r.get(
        "/fail/*",
        route_handler(|_, rw, req| {
            Box::pin(async {
                match req.path.as_str() {
                    "/fail/error" => Err(Error::new(
                        errctx::Error::text("no image").with_status_code(422),
                        "test",
                    )),
                    "/fail/panic" => panic!("test panic"),
                    "/fail/abort" => abort_handler(),
                    _ => {
                        rw.write(vec![b'x'; 5000]).await.unwrap();
                        abort_handler()
                    }
                }
            })
        }),
        &[Router::with_panic, Router::with_report_error],
    );
    r.get(
        "/bare-panic",
        route_handler(|_, _, _| Box::pin(async { panic!("not recovered") })),
        &[],
    );
    r.head("/*", Router::ok_handler(), &[]);
    r
}

fn config() -> Config {
    Config {
        bind: "127.0.0.1:0".to_owned(),
        ..Config::default()
    }
}

fn start(router: Router) -> Server {
    Server::start(CancellationToken::new(), Arc::new(router)).unwrap()
}

async fn connect(server: &Server) -> TcpStream {
    let Addr::Tcp(addr) = server.addr else {
        panic!("not a TCP address");
    };
    TcpStream::connect(addr).await.unwrap()
}

async fn read_to_end(stream: &mut TcpStream) -> String {
    let mut response = Vec::new();
    // A cut connection can end with a reset.
    let _ = timeout(LIMIT, stream.read_to_end(&mut response))
        .await
        .unwrap();
    String::from_utf8(response).unwrap()
}

/// Sends a request that closes the connection, returns the whole answer.
async fn send(server: &Server, line: &str) -> String {
    let mut stream = connect(server).await;
    let request = format!("{line} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    read_to_end(&mut stream).await
}

fn split(response: &str) -> (&str, &str) {
    response.split_once("\r\n\r\n").unwrap()
}

#[tokio::test]
async fn responses() {
    let server = start(router(config()));

    let response = send(&server, "GET /stream").await;
    let (head, body) = split(&response);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("\r\nTransfer-Encoding: chunked"), "{head}");
    assert!(head.contains("\r\nContent-Type: image/png"), "{head}");
    assert!(head.contains("\r\nServer: imgproxy"), "{head}");
    assert!(head.contains("\r\nX-Request-Id: "), "{head}");
    assert!(
        head.contains("\r\nCache-Control: max-age=31536000, public"),
        "{head}"
    );
    for part in ["a", "b", "c"] {
        assert_eq!(body.matches(part).count() / 3000, 1, "{part}");
    }
    assert!(body.ends_with("0\r\n\r\n"));

    let response = send(&server, "GET /unknown").await;
    let (head, body) = split(&response);
    assert!(head.starts_with("HTTP/1.1 404 Not Found\r\n"), "{head}");
    assert!(head.contains("\r\nContent-Length: 1"), "{head}");
    assert_eq!(body, " ");

    let response = send(&server, "GET /fail/error").await;
    let (head, body) = split(&response);
    assert!(head.starts_with("HTTP/1.1 422 "), "{head}");
    assert!(head.contains("\r\nContent-Type: text/plain"), "{head}");
    assert_eq!(body, "Internal error");

    let response = send(&server, "GET /fail/panic").await;
    let (head, body) = split(&response);
    assert!(head.starts_with("HTTP/1.1 500 "), "{head}");
    assert_eq!(body, "Internal error");

    let response = send(&server, "HEAD /any").await;
    let (head, body) = split(&response);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("\r\nContent-Length: 1"), "{head}");
    assert!(!head.contains("Transfer-Encoding"), "{head}");
    assert_eq!(body, "");

    server.shutdown().await;
}

#[tokio::test]
async fn aborted_responses() {
    let server = start(router(config()));

    assert_eq!(send(&server, "GET /fail/abort").await, "");
    assert_eq!(send(&server, "GET /bare-panic").await, "");

    let response = send(&server, "GET /fail/abort-after-headers").await;
    assert!(!response.ends_with("0\r\n\r\n"), "{response}");
    // The server still works.
    assert!(send(&server, "GET /unknown").await.contains(" 404 "));

    server.shutdown().await;
}

#[tokio::test]
async fn bad_requests() {
    let server = start(router(config()));

    let response = send(&server, "GET /100%").await;
    assert!(
        response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{response}"
    );
    assert!(response.ends_with("\r\n\r\n400 Bad Request"), "{response}");

    let mut stream = connect(&server).await;
    stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let response = read_to_end(&mut stream).await;
    assert!(response.contains("missing required Host header"));

    assert!(send(&server, "OPTIONS *").await.contains(" 200 OK"));

    server.shutdown().await;
}

async fn get_keep_alive(stream: &mut TcpStream) -> String {
    let request = b"GET /unknown HTTP/1.1\r\nHost: test\r\n\r\n";
    stream.write_all(request).await.unwrap();

    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n ") {
        let n = timeout(LIMIT, stream.read_buf(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0, "the connection is closed");
    }
    String::from_utf8(response).unwrap()
}

#[tokio::test]
async fn keep_alive_and_idle_timeout() {
    let server = start(router(Config {
        read_request_timeout: 300.milliseconds(),
        keep_alive_timeout: 1500.milliseconds(),
        ..config()
    }));
    let mut stream = connect(&server).await;

    get_keep_alive(&mut stream).await;
    // Longer than the read timeout, shorter than the idle one.
    tokio::time::sleep(Duration::from_millis(600)).await;
    get_keep_alive(&mut stream).await;

    let started = Instant::now();
    assert_eq!(read_to_end(&mut stream).await, "");
    assert!(started.elapsed() > Duration::from_millis(1000));

    server.shutdown().await;
}

#[tokio::test]
async fn read_timeout() {
    let server = start(router(Config {
        read_request_timeout: 300.milliseconds(),
        ..config()
    }));
    let mut stream = connect(&server).await;
    stream.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();

    let started = Instant::now();
    assert_eq!(read_to_end(&mut stream).await, "");
    assert!(started.elapsed() < Duration::from_secs(5));

    server.shutdown().await;
}

#[tokio::test]
async fn disabled_keep_alive() {
    let server = start(router(Config {
        keep_alive_timeout: 0.seconds(),
        ..config()
    }));
    let mut stream = connect(&server).await;
    let response = get_keep_alive(&mut stream).await;

    assert!(response.contains("\r\nConnection: close"), "{response}");
    assert_eq!(read_to_end(&mut stream).await, "");

    server.shutdown().await;
}

/// A client that does not read must not hold the handler longer than the write
/// timeout.
#[tokio::test]
async fn write_timeout() {
    let failed = Arc::new(AtomicBool::new(false));
    let handler_failed = Arc::clone(&failed);

    let mut config = config();
    config.response_writer.write_response_timeout = 300.milliseconds();
    let mut router = router(config);
    router.get(
        "/endless",
        route_handler(move |_, rw, req| {
            let failed = Arc::clone(&handler_failed);
            Box::pin(async move {
                let chunk = bytes::Bytes::from(vec![0; 1 << 16]);
                while rw.write(chunk.clone()).await.is_ok() {}
                assert!(req.context().check_timeout().is_some());
                failed.store(true, Ordering::Release);
                abort_handler()
            })
        }),
        &[],
    );
    let server = start(router);

    let mut stream = connect(&server).await;
    stream
        .write_all(b"GET /endless HTTP/1.1\r\nHost: test\r\n\r\n")
        .await
        .unwrap();

    timeout(Duration::from_secs(5), async {
        while !failed.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    server.shutdown().await;
}

#[tokio::test]
async fn client_disconnect_cancels_the_context() {
    let status = Arc::new(tokio::sync::Mutex::new(None));
    let handler_status = Arc::clone(&status);
    let entered = Arc::new(tokio::sync::Notify::new());
    let handler_entered = Arc::clone(&entered);

    let mut router = router(config());
    router.get(
        "/wait",
        route_handler(move |_, _, req| {
            let status = Arc::clone(&handler_status);
            let entered = Arc::clone(&handler_entered);
            Box::pin(async move {
                entered.notify_one();
                req.context().cancelled().await;
                let err = req.context().check_timeout().unwrap();
                *status.lock().await = Some(err.status_code());
                Ok(())
            })
        }),
        &[],
    );
    let server = start(router);

    let mut stream = connect(&server).await;
    stream
        .write_all(b"GET /wait HTTP/1.1\r\nHost: test\r\n\r\n")
        .await
        .unwrap();
    entered.notified().await;
    drop(stream);

    // Waits for the handler, too.
    let started = Instant::now();
    server.shutdown().await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(*status.lock().await, Some(499));
}

#[tokio::test]
async fn max_clients() {
    let server = start(router(Config {
        max_clients: 1,
        ..config()
    }));

    let mut first = connect(&server).await;
    get_keep_alive(&mut first).await;

    let mut second = connect(&server).await;
    let second = tokio::spawn(async move { get_keep_alive(&mut second).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!second.is_finished());

    drop(first);
    assert!(second.await.unwrap().contains(" 404 "));

    server.shutdown().await;
}

#[tokio::test]
async fn graceful_shutdown() {
    let mut router = router(config());
    router.get(
        "/slow",
        route_handler(|_, rw, _| {
            Box::pin(async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                rw.write("done").await.unwrap();
                Ok(())
            })
        }),
        &[],
    );
    let cancel = CancellationToken::new();
    let server = Server::start(cancel.clone(), Arc::new(router)).unwrap();

    let mut idle = connect(&server).await;
    get_keep_alive(&mut idle).await;
    let mut stream = connect(&server).await;
    stream
        .write_all(b"GET /slow HTTP/1.1\r\nHost: test\r\n\r\n")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let started = Instant::now();
    server.shutdown().await;
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(cancel.is_cancelled());

    assert!(read_to_end(&mut stream).await.ends_with("done"));
    assert_eq!(read_to_end(&mut idle).await, "");
    let Addr::Tcp(addr) = server.addr else {
        panic!("not a TCP address");
    };
    assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn start_server_with_invalid_bind() {
    let cancel = CancellationToken::new();
    let router = router(Config {
        bind: "-1.-1.-1.-1".to_owned(),
        ..config()
    });

    let err = Server::start(cancel.clone(), Arc::new(router))
        .err()
        .unwrap();
    assert_eq!(
        err.to_string(),
        "can't start server: listen tcp: address -1.-1.-1.-1: missing port in address"
    );
    assert!(cancel.is_cancelled());
}

// Go: the caller defers `Shutdown`; here a dropped server must not leave the
// listener behind.
#[tokio::test]
async fn dropped_server_stops_accepting() {
    let server = start(router(config()));
    let Addr::Tcp(addr) = server.addr.clone() else {
        panic!("not a TCP address");
    };
    drop(connect(&server).await);

    drop(server);

    let refused = async {
        while TcpStream::connect(addr).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), refused)
        .await
        .expect("the listener is still open");
}
