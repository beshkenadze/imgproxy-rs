use std::sync::atomic::{AtomicUsize, Ordering};

use http::HeaderMap;
use imgproxy_storage::ContextError;
use time::Duration as ConfigDuration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::*;

#[test]
fn verify_source_networks() {
    for (name, addr, allow_loopback, allow_link_local, allow_private, expect_err) in [
        ("Invalid IP address", "not-an-ip", true, true, true, true),
        (
            "Loopback local not allowed",
            "127.0.0.1",
            false,
            true,
            true,
            true,
        ),
        (
            "Loopback local allowed",
            "127.0.0.1",
            true,
            true,
            true,
            false,
        ),
        (
            "Unspecified (0.0.0.0) not allowed",
            "0.0.0.0",
            false,
            true,
            true,
            true,
        ),
        (
            "Link local unicast not allowed",
            "169.254.0.1",
            true,
            false,
            true,
            true,
        ),
        (
            "Link local unicast allowed",
            "169.254.0.1",
            true,
            true,
            true,
            false,
        ),
        (
            "Private address not allowed",
            "192.168.0.1",
            true,
            true,
            false,
            true,
        ),
        (
            "Private address allowed",
            "192.168.0.1",
            true,
            true,
            true,
            false,
        ),
        (
            "Global unicast should be allowed",
            "8.8.8.8",
            false,
            false,
            false,
            false,
        ),
        (
            "Port in address with global IP",
            "8.8.8.8:8080",
            false,
            false,
            false,
            false,
        ),
        (
            "CGNAT 100.64.0.1 not allowed",
            "100.64.0.1",
            true,
            true,
            false,
            true,
        ),
        (
            "CGNAT 100.64.0.1 allowed",
            "100.64.0.1",
            true,
            true,
            true,
            false,
        ),
        (
            "IPv4-compatible 10.0.0.1 not allowed",
            "::10.0.0.1",
            true,
            true,
            false,
            true,
        ),
        (
            "6to4 embedding 192.168.1.1 not allowed",
            "2002:c0a8:0101::",
            true,
            true,
            false,
            true,
        ),
        (
            "NAT64 well-known 172.16.0.1 not allowed",
            "64:ff9b::172.16.0.1",
            true,
            true,
            false,
            true,
        ),
        (
            "NAT64 well-known CGNAT 100.64.0.1 not allowed",
            "64:ff9b::100.64.0.1",
            true,
            true,
            false,
            true,
        ),
        (
            "NAT64 local-use /96 10.77.0.10 not allowed",
            "[64:ff9b:1::a4d:a]:80",
            true,
            true,
            false,
            true,
        ),
        (
            "NAT64 local-use /96 CGNAT 100.64.0.10 not allowed",
            "64:ff9b:1::6440:a",
            true,
            true,
            false,
            true,
        ),
        (
            "NAT64 local-use /48 10.77.0.10 not allowed",
            "64:ff9b:1:a4d:0:a00::",
            true,
            true,
            false,
            true,
        ),
        (
            "NAT64 local-use /96 link-local 169.254.169.254 not allowed",
            "64:ff9b:1::a9fe:a9fe",
            true,
            false,
            true,
            true,
        ),
        (
            "NAT64 local-use /96 loopback 127.0.0.1 not allowed",
            "64:ff9b:1::7f00:1",
            false,
            true,
            true,
            true,
        ),
        (
            "NAT64 local-use /96 public 203.0.113.10 allowed",
            "64:ff9b:1::cb00:710a",
            false,
            false,
            false,
            false,
        ),
        (
            "NAT64 local-use /96 public 8.8.8.8 allowed",
            "64:ff9b:1::808:808",
            false,
            false,
            false,
            false,
        ),
        (
            "IPv4-compatible 8.8.8.8 allowed",
            "::8.8.8.8",
            false,
            false,
            false,
            false,
        ),
        (
            "NAT64 well-known 8.8.8.8 allowed",
            "64:ff9b::8.8.8.8",
            false,
            false,
            false,
            false,
        ),
    ] {
        let config = Config {
            allow_loopback_source_addresses: allow_loopback,
            allow_link_local_source_addresses: allow_link_local,
            allow_private_source_addresses: allow_private,
            ..Config::default()
        };

        let res = verify_source_network(addr, &config);
        assert_eq!(res.is_err(), expect_err, "{name}");
    }
}

/// Serves every connection with `handler` until the runtime stops.
async fn serve<F, Fut>(handler: F) -> SocketAddr
where
    F: Fn(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(handler(conn));
        }
    });
    addr
}

/// Returns `None` if the client closed the connection.
async fn read_request(conn: &mut TcpStream) -> Option<String> {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        data.push(conn.read_u8().await.ok()?);
    }
    Some(String::from_utf8(data).unwrap())
}

/// Answers every request on the connection with the request itself.
async fn echo(mut conn: TcpStream) {
    while let Some(req) = read_request(&mut conn).await {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", req.len());
        conn.write_all((head + &req).as_bytes()).await.unwrap();
    }
}

fn loopback_config() -> Config {
    Config {
        allow_loopback_source_addresses: true,
        ..Config::default()
    }
}

fn request(url: &str) -> Request {
    Request {
        ctx: Context::default(),
        url: Url::parse(url).unwrap(),
        headers: HeaderMap::new(),
    }
}

async fn fetch(config: &Config, url: &str) -> Result<String> {
    let transport = HttpTransport::new(true, config)?;
    let mut body = transport.round_trip(&request(url)).await?.into_body();
    let mut data = String::new();
    body.read_to_string(&mut data).await?;
    Ok(data)
}

#[tokio::test]
async fn request_on_the_wire() {
    let addr = serve(echo).await;

    let req = fetch(
        &loopback_config(),
        &format!("http://{addr}/a%2Fb|c?q=%20&r"),
    )
    .await
    .unwrap();
    let mut lines: Vec<_> = req.trim_end().split("\r\n").collect();
    lines[1..].sort_unstable();

    // `Accept` is the only difference from Go, the client always adds it.
    let host = format!("Host: {addr}");
    assert_eq!(
        lines,
        [
            "GET /a/b%7Cc?q=%20&r HTTP/1.1",
            "Accept: */*",
            host.as_str()
        ]
    );
}

#[tokio::test]
async fn disallowed_addresses_are_not_dialed() {
    static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
    let addr = serve(async |_| {
        CONNECTIONS.fetch_add(1, Ordering::SeqCst);
    })
    .await;
    let port = addr.port();

    for host in [
        "127.0.0.1",
        "localhost",
        "LOCALHOST",
        "localhost.",
        "mixed.test",
        "127.1",
        "0177.0.0.1",
        "0x7f000001",
        "2130706433",
        "127.0.0.1.",
        "0.0.0.0",
        "0",
        "[::1]",
        "[::]",
        "[::ffff:127.0.0.1]",
        "[::127.0.0.1]",
        "[64:ff9b::7f00:1]",
        "①②⑦.0.0.1",
    ] {
        let err = fetch(&Config::default(), &format!("http://{host}:{port}/"))
            .await
            .unwrap_err();

        assert!(err.is::<SourceAddressError>(), "{host}: {err:?}");
        assert_eq!(err.status_code(), 404);
        assert_eq!(err.public_message(), "Invalid source URL");
        let message = err.to_string();
        let kind = if host == "mixed.test" {
            "Link-local"
        } else {
            "Loopback"
        };
        assert!(
            message.starts_with(&format!("{kind} source address is not allowed: "))
                && message.ends_with(&format!(":{port}")),
            "{host}: {message}"
        );
    }

    let config = Config {
        allow_private_source_addresses: false,
        ..Config::default()
    };
    for (url, expected) in [
        (
            "http://169.254.169.254/",
            "Link-local source address is not allowed: 169.254.169.254:80",
        ),
        (
            "https://[fe80::1]/",
            "Link-local source address is not allowed: [fe80::1]:443",
        ),
        (
            "http://10.0.0.1/",
            "Private source address is not allowed: 10.0.0.1:80",
        ),
    ] {
        let err = fetch(&config, url).await.unwrap_err();
        assert_eq!(err.to_string(), expected);
    }

    assert_eq!(CONNECTIONS.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn hosts_with_allowed_addresses() {
    let addr = serve(echo).await;

    // The disallowed address of the second host is skipped.
    for host in ["localhost", "mixed.test"] {
        let host = format!("{host}:{}", addr.port());
        let req = fetch(&loopback_config(), &format!("http://{host}/"))
            .await
            .unwrap();
        assert!(req.contains(&format!("Host: {host}\r\n")), "{req}");
    }
}

#[tokio::test]
async fn address_of_the_proxy_is_verified() {
    let addr = serve(echo).await;

    let by_name = format!("localhost:{}", addr.port());
    let by_ip = addr.to_string();
    for (scheme, proxy) in [("http", &by_ip), ("http", &by_name), ("socks5", &by_ip)] {
        let mut config = Config::default();
        config.proxy.http_proxy = format!("{scheme}://{proxy}");

        let err = fetch(&config, "http://example.invalid/").await.unwrap_err();
        assert!(
            err.is::<SourceAddressError>(),
            "{scheme}://{proxy}: {err:?}"
        );
    }

    // The proxy is dialed instead of the source, so the source is not verified.
    let mut config = loopback_config();
    config.allow_link_local_source_addresses = false;
    config.proxy.http_proxy = format!("http://user:pass@{addr}");

    for host in ["example.invalid", "169.254.169.254"] {
        let req = fetch(&config, &format!("http://{host}/x")).await.unwrap();
        assert!(
            req.starts_with(&format!("GET http://{host}/x HTTP/1.1\r\n")),
            "{req}"
        );
        assert!(
            req.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"),
            "{req}"
        );
    }
}

/// The SOCKS connector drops the cause of the error, so the error has another
/// type, but the address is not dialed.
#[tokio::test]
async fn address_of_a_socks_proxy_with_a_host_name_is_verified() {
    static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
    let addr = serve(async |_| {
        CONNECTIONS.fetch_add(1, Ordering::SeqCst);
    })
    .await;

    for (mut config, connections) in [(Config::default(), 0), (loopback_config(), 1)] {
        config.client_keep_alive_timeout = ConfigDuration::ZERO;
        config.proxy.http_proxy = format!("socks5://localhost:{}", addr.port());

        fetch(&config, "http://example.invalid/").await.unwrap_err();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(CONNECTIONS.load(Ordering::SeqCst), connections);
    }
}

#[tokio::test]
async fn keep_alive() {
    static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
    let addr = serve(async |conn| {
        CONNECTIONS.fetch_add(1, Ordering::SeqCst);
        echo(conn).await;
    })
    .await;
    let url = format!("http://{addr}/");

    for (timeout, connections, closes) in [(90, 1, false), (0, 3, true)] {
        CONNECTIONS.store(0, Ordering::SeqCst);
        let config = Config {
            client_keep_alive_timeout: ConfigDuration::seconds(timeout),
            ..loopback_config()
        };
        let transport = HttpTransport::new(true, &config).unwrap();

        for _ in 0..3 {
            let mut body = transport
                .round_trip(&request(&url))
                .await
                .unwrap()
                .into_body();
            let mut req = String::new();
            body.read_to_string(&mut req).await.unwrap();
            assert_eq!(req.contains("Connection: close"), closes);
            drop(body);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        assert_eq!(CONNECTIONS.load(Ordering::SeqCst), connections);
    }
}

/// The server closes the connection when it gets the second request on it.
#[tokio::test]
async fn request_on_a_stale_connection_is_repeated() {
    let addr = serve(async |mut conn| {
        if read_request(&mut conn).await.is_some() {
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
            read_request(&mut conn).await;
        }
    })
    .await;

    let transport = HttpTransport::new(true, &loopback_config()).unwrap();
    let url = format!("http://{addr}/");

    for i in 0..3 {
        let res = transport.round_trip(&request(&url)).await;
        let mut data = String::new();
        res.unwrap_or_else(|err| panic!("request {i}: {err}"))
            .into_body()
            .read_to_string(&mut data)
            .await
            .unwrap();
        assert_eq!(data, "ok");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Go repeats a request only if it failed on a reused connection.
#[tokio::test]
async fn request_on_a_new_connection_is_not_repeated() {
    static REQUESTS: AtomicUsize = AtomicUsize::new(0);
    let addr = serve(async |mut conn| {
        while let Some(req) = read_request(&mut conn).await {
            REQUESTS.fetch_add(1, Ordering::SeqCst);
            if req.starts_with("GET /lost ") {
                return;
            }
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
        }
    })
    .await;

    let transport = HttpTransport::new(true, &loopback_config()).unwrap();
    let lost = request(&format!("http://{addr}/lost"));

    transport.round_trip(&lost).await.err().unwrap();
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 1);

    let res = transport
        .round_trip(&request(&format!("http://{addr}/")))
        .await;
    let mut data = Vec::new();
    res.unwrap()
        .into_body()
        .read_to_end(&mut data)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;

    // The first attempt is on the reused connection, the second one is not.
    transport.round_trip(&lost).await.err().unwrap();
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 4);
}

/// Both URLs have the same port, but only one has it in the spelling of
/// `NO_PROXY`. They must not share a connection either.
#[tokio::test]
async fn no_proxy_port_is_compared_as_it_is_spelled() {
    let source = serve(echo).await;
    let proxy = serve(echo).await;
    let port = source.port();

    let mut config = Config {
        allow_private_source_addresses: true,
        ..loopback_config()
    };
    config.proxy.http_proxy = proxy.to_string();
    config.proxy.no_proxy = format!("localhost.:{port}");
    let transport = HttpTransport::new(true, &config).unwrap();

    for (port, is_proxied) in [
        (format!("{port}"), false),
        (format!("0{port}"), true),
        (format!("{port}"), false),
    ] {
        let url = format!("http://localhost.:{port}/x");
        let res = transport.round_trip(&request(&url)).await.unwrap();
        let mut req = String::new();
        res.into_body().read_to_string(&mut req).await.unwrap();

        assert_eq!(req.starts_with("GET http://"), is_proxied, "{url}: {req}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn chunked_response_has_no_length() {
    let addr = serve(async |mut conn| {
        read_request(&mut conn).await;
        conn.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n",
        )
        .await
        .unwrap();
    })
    .await;

    let transport = HttpTransport::new(true, &loopback_config()).unwrap();
    let res = transport
        .round_trip(&request(&format!("http://{addr}/")))
        .await
        .unwrap();
    assert!(res.headers().is_empty());
    assert_eq!(imgproxy_storage::content_length(&res), -1);

    let mut data = Vec::new();
    res.into_body().read_to_end(&mut data).await.unwrap();
    assert_eq!(data, b"abc");
}

#[tokio::test]
async fn truncated_bodies_are_unexpected_eof() {
    for head in [
        "Content-Length: 100\r\n\r\nabc",
        "Transfer-Encoding: chunked\r\n\r\n64\r\nabc",
        "Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
    ] {
        let addr = serve(move |mut conn| async move {
            read_request(&mut conn).await;
            conn.write_all(format!("HTTP/1.1 200 OK\r\n{head}").as_bytes())
                .await
                .unwrap();
        })
        .await;

        let transport = HttpTransport::new(true, &loopback_config()).unwrap();
        let res = transport
            .round_trip(&request(&format!("http://{addr}/")))
            .await
            .unwrap();

        let mut data = Vec::new();
        let err = res.into_body().read_to_end(&mut data).await.unwrap_err();
        assert_eq!(data, b"abc", "{head:?}");
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof, "{head:?}");
        assert_eq!(err.to_string(), "unexpected EOF");
    }
}

/// Sends the headers and three bytes, then reports when the client is gone.
async fn stalled_server() -> (SocketAddr, tokio::sync::mpsc::UnboundedReceiver<()>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let addr = serve(move |mut conn| {
        let tx = tx.clone();
        async move {
            read_request(&mut conn).await;
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc")
                .await
                .unwrap();
            assert!(read_request(&mut conn).await.is_none());
            tx.send(()).unwrap();
        }
    })
    .await;
    (addr, rx)
}

#[tokio::test]
async fn context_stops_the_reading_of_the_body() {
    for expected in [ContextError::Canceled, ContextError::DeadlineExceeded] {
        let token = CancellationToken::new();
        let (addr, mut client_gone) = stalled_server().await;
        let transport = HttpTransport::new(true, &loopback_config()).unwrap();
        let mut req = request(&format!("http://{addr}/"));
        req.ctx = match expected {
            ContextError::Canceled => Context::new(token.clone()),
            ContextError::DeadlineExceeded => {
                Context::default().with_timeout(Duration::from_secs(1))
            }
        };

        let mut body = transport.round_trip(&req).await.unwrap().into_body();
        let mut buf = [0; 3];
        body.read_exact(&mut buf).await.unwrap();

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            token.cancel();
        });

        for _ in 0..2 {
            let err = Error::from(body.read(&mut buf).await.unwrap_err());
            assert_eq!(err.downcast_ref::<ContextError>(), Some(&expected));
        }

        // The body is still alive, but the download is not.
        client_gone.recv().await.unwrap();
        drop(body);
    }
}

#[tokio::test]
async fn dropping_the_body_or_the_request_stops_the_download() {
    let (addr, mut client_gone) = stalled_server().await;
    let transport = HttpTransport::new(true, &loopback_config()).unwrap();
    let res = transport
        .round_trip(&request(&format!("http://{addr}/")))
        .await
        .unwrap();
    drop(res);
    client_gone.recv().await.unwrap();

    let (tx, mut client_gone) = tokio::sync::mpsc::unbounded_channel();
    let addr = serve(move |mut conn| {
        let tx = tx.clone();
        async move {
            read_request(&mut conn).await.unwrap();
            assert!(read_request(&mut conn).await.is_none());
            tx.send(()).unwrap();
        }
    })
    .await;
    let req = request(&format!("http://{addr}/"));
    tokio::time::timeout(Duration::from_millis(100), transport.round_trip(&req))
        .await
        .err()
        .unwrap();
    client_gone.recv().await.unwrap();
}

#[tokio::test]
async fn connection_error_has_causes_and_no_url() {
    // Nothing listens on the port after the listener is dropped.
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };

    let err = fetch(
        &loopback_config(),
        &format!("http://127.0.0.1:{port}/?secret"),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("refused") && !err.contains("secret"), "{err}");
}

/// A server with a self-signed certificate that closes the connections without
/// the close_notify alert.
async fn serve_tls(response: &'static [u8]) -> SocketAddr {
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    use tokio_rustls::rustls::{ServerConfig, crypto::aws_lc_rs};

    let cert = CertificateDer::from(&include_bytes!("../../testdata/self-signed-cert.der")[..]);
    let key = PrivatePkcs8KeyDer::from(&include_bytes!("../../testdata/self-signed-key.der")[..]);
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));

    serve(move |conn| {
        let acceptor = acceptor.clone();
        async move {
            // The client gives up if it does not accept the certificate.
            let Ok(mut conn) = acceptor.accept(conn).await else {
                return;
            };
            let mut req = Vec::new();
            while !req.ends_with(b"\r\n\r\n") {
                req.push(conn.read_u8().await.unwrap());
            }
            conn.write_all(response).await.unwrap();
            conn.flush().await.unwrap();
            conn.into_inner().0.shutdown().await.unwrap();
        }
    })
    .await
}

#[tokio::test]
async fn tls_verification_can_be_disabled() {
    let addr = serve_tls(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await;
    let url = format!("https://localhost:{}/", addr.port());

    let err = fetch(&loopback_config(), &url).await.unwrap_err();
    assert!(err.to_string().contains("certificate"), "{err}");

    let config = Config {
        ignore_ssl_verification: true,
        ..loopback_config()
    };
    assert_eq!(fetch(&config, &url).await.unwrap(), "ok");
}

#[tokio::test]
async fn missing_close_notify() {
    let config = Config {
        ignore_ssl_verification: true,
        ..loopback_config()
    };

    for (response, is_complete) in [
        (&b"HTTP/1.1 200 OK\r\n\r\nok"[..], true),
        (b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nok", false),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n",
            false,
        ),
    ] {
        let addr = serve_tls(response).await;
        let res = fetch(&config, &format!("https://{addr}/")).await;

        if is_complete {
            assert_eq!(res.unwrap(), "ok");
        } else {
            assert_eq!(res.unwrap_err().to_string(), "unexpected EOF");
        }
    }
}
