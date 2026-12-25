//! Port of `cli/healthcheck.go`.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use bytes::Bytes;
use http::StatusCode;
use http::header::HOST;
use http_body_util::{BodyExt, Empty};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use imgproxy_base::errctx::Result;
use imgproxy_base::oserr::syscall_error;
use imgproxy_env::Env;
use imgproxy_server::Config;
use imgproxy_server::reuseport::{op_error, resolve_tcp, unix_sock_addr};
use socket2::{Domain, Socket, Type};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};
use tokio::runtime::Builder;

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// Asks a running imgproxy instance for its health and prints the answer.
/// Returns whether the instance is healthy.
pub(crate) fn healthcheck(env: &Env) -> Result<bool> {
    let config = Config::load_from_env(env)?;

    let runtime = Builder::new_current_thread().enable_all().build()?;
    let (ok, output) = runtime.block_on(check(&config));

    eprintln!("{output}");
    Ok(ok)
}

async fn check(config: &Config) -> (bool, String) {
    let url = format!("http://imgproxy{}/health", config.path_prefix);

    match get(config, &url).await {
        Ok((StatusCode::OK, msg)) => (true, msg),
        Ok((_, msg)) => (false, format!("{msg}\nhealthcheck failed: {msg}")),
        Err(err) => {
            // Go prints it, and then the `cli` package does.
            let err = format!("Get {url:?}: {err}");
            (false, format!("{err}\n{err}"))
        }
    }
}

async fn get(config: &Config, url: &str) -> Result<(StatusCode, String)> {
    let stream = dial(config.network, &config.bind).await?;

    let (mut sender, conn) = http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(conn);

    let path = url.trim_start_matches("http://imgproxy");
    let req = http::Request::get(path)
        .header(HOST, "imgproxy")
        .body(Empty::<Bytes>::new())?;
    let res = sender.send_request(req).await?;

    let status = res.status();
    let mut body = res.into_body();
    let mut msg = Vec::new();
    // Go: `msg, _ := io.ReadAll(res.Body)` keeps what it read before an error.
    while let Some(Ok(frame)) = body.frame().await {
        if let Ok(data) = frame.into_data() {
            msg.extend_from_slice(&data);
        }
    }
    Ok((status, String::from_utf8_lossy(&msg).into_owned()))
}

/// Go `net.Dial`, with its error texts.
async fn dial(network: &str, address: &str) -> io::Result<Box<dyn Stream>> {
    let unix =
        |ty| dial_unix(address, ty).map_err(|err| op_error("dial", network, Some(address), &err));

    match network {
        "unix" => unix(Type::STREAM),
        "unixpacket" => unix(Type::SEQPACKET),
        _ => dial_tcp(network, address).await,
    }
}

async fn dial_tcp(network: &str, address: &str) -> io::Result<Box<dyn Stream>> {
    let resolved =
        resolve_tcp(network, address).map_err(|err| op_error("dial", network, None, &err))?;

    // Go tries the addresses of the family of the first one, then the others,
    // and returns the first error.
    let primary_is_v4 = resolved.addrs[0].is_ipv4();
    let (primaries, fallbacks): (Vec<SocketAddr>, Vec<SocketAddr>) = resolved
        .addrs
        .iter()
        .partition(|addr| addr.is_ipv4() == primary_is_v4);

    let mut first_err = None;
    for addr in primaries.into_iter().chain(fallbacks) {
        // The system connects to itself for an unspecified address.
        let target = match addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => {
                SocketAddr::from((Ipv4Addr::LOCALHOST, addr.port()))
            }
            IpAddr::V6(ip) if ip.is_unspecified() => {
                SocketAddr::from((Ipv6Addr::LOCALHOST, addr.port()))
            }
            _ => addr,
        };
        match TcpStream::connect(target).await {
            Ok(stream) => return Ok(Box::new(stream)),
            Err(err) => {
                let err = syscall_error("connect", err);
                first_err.get_or_insert(op_error(
                    "dial",
                    network,
                    Some(&resolved.display(&addr)),
                    &err,
                ));
            }
        }
    }

    Err(first_err.expect("the address list is never empty"))
}

fn dial_unix(path: &str, ty: Type) -> io::Result<Box<dyn Stream>> {
    let addr = unix_sock_addr(path, "connect")?;

    let socket = Socket::new(Domain::UNIX, ty, None).map_err(|err| syscall_error("socket", err))?;
    socket
        .connect(&addr)
        .map_err(|err| syscall_error("connect", err))?;
    socket.set_nonblocking(true)?;
    Ok(Box::new(UnixStream::from_std(socket.into())?))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use imgproxy_app::{Config as AppConfig, Imgproxy};
    use imgproxy_base::context::Context;
    use imgproxy_server::reuseport::Addr;
    use imgproxy_server::{Router, Server};
    use tokio_util::sync::CancellationToken;

    use super::*;

    async fn start(server: Config) -> Server {
        imgproxy_vips::init_for_tests();

        let config = AppConfig {
            server,
            ..AppConfig::default()
        };
        let instance = Imgproxy::new(
            &Context::new(CancellationToken::new()),
            config,
            &Env::default(),
        )
        .await
        .unwrap();
        let router: Router = instance.build_router().unwrap();
        Server::start(CancellationToken::new(), Arc::new(router)).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn healthy_over_tcp() {
        let mut config = Config {
            bind: "127.0.0.1:0".to_owned(),
            path_prefix: "/prefix".to_owned(),
            ..Config::default()
        };
        let server = start(config.clone()).await;
        let Addr::Tcp(addr) = server.addr else {
            panic!("not a TCP address");
        };

        // Without a host, like the default bind address.
        config.bind = format!(":{}", addr.port());
        assert_eq!(check(&config).await, (true, "imgproxy is running".into()));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "a sandbox can forbid to listen on a unix socket"]
    async fn healthy_over_unix_socket() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            network: "unix",
            bind: dir.path().join("s").to_str().unwrap().to_owned(),
            ..Config::default()
        };
        let _server = start(config.clone()).await;

        assert_eq!(check(&config).await, (true, "imgproxy is running".into()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unhealthy() {
        let mut config = Config {
            bind: "127.0.0.1:0".to_owned(),
            ..Config::default()
        };
        let server = start(config.clone()).await;
        config.bind = server.addr.to_string();
        // The server has no handler there.
        config.path_prefix = "/.well-known".to_owned();

        let (ok, output) = check(&config).await;
        assert!(!ok);
        assert!(output.contains("\nhealthcheck failed: "), "{output}");
    }

    // Go ignores the error of reading the body.
    #[tokio::test]
    async fn truncated_body_is_healthy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = Config {
            bind: listener.local_addr().unwrap().to_string(),
            ..Config::default()
        };
        tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = conn.read(&mut request).await.unwrap();
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nOK")
                .await
                .unwrap();
        });

        assert_eq!(check(&config).await, (true, "OK".into()));
    }

    #[tokio::test]
    async fn not_running() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let config = Config {
            bind: listener.local_addr().unwrap().to_string(),
            ..Config::default()
        };
        drop(listener);

        let (ok, output) = check(&config).await;
        assert!(!ok);
        assert!(
            output.starts_with("Get \"http://imgproxy/health\": dial tcp 127.0.0.1:"),
            "{output}"
        );
    }
}
