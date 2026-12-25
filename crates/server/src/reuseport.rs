//! Port of the Go `reuseport` package, with the address rules and the error
//! texts of Go's `net`. Service names as ports and IPv6 zones are not
//! supported.

use imgproxy_base::oserr::syscall_error;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;

use socket2::{Domain, SockAddr, SockRef, Socket, TcpKeepalive, Type};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, UnixListener};

use crate::split_host_port;

/// The kernel lowers it to its own limit, which is what Go uses.
const BACKLOG: i32 = 65535;
const KEEP_ALIVE: std::time::Duration = std::time::Duration::from_secs(15);

pub enum Listener {
    Tcp(TcpListener),
    Unix(UnixListener, SocketFile),
}

/// Removes the file of a Unix socket when dropped. Like Go, it leaves a name
/// that starts with `@` alone: on Linux that is an abstract socket, which has
/// no file, and a file of that name belongs to somebody else.
pub struct SocketFile {
    path: PathBuf,
    remove: bool,
}

impl SocketFile {
    pub(crate) fn new(address: &str) -> Self {
        Self {
            path: address.into(),
            remove: !address.starts_with('@'),
        }
    }
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        if self.remove {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Go `net.Addr`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addr {
    Tcp(SocketAddr),
    Unix(PathBuf),
}

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(addr) => addr.fmt(f),
            Self::Unix(path) => path.display().fmt(f),
        }
    }
}

pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

impl Listener {
    pub fn addr(&self) -> io::Result<Addr> {
        match self {
            Self::Tcp(l) => l.local_addr().map(Addr::Tcp),
            Self::Unix(_, file) => Ok(Addr::Unix(file.path.clone())),
        }
    }

    /// Returns the connection and the address of the client in the Go format.
    pub(crate) async fn accept(&self) -> io::Result<(Box<dyn Stream>, String)> {
        match self {
            Self::Tcp(l) => {
                let (stream, addr) = l.accept().await?;

                // The defaults of Go. As there, a failure is not an error.
                let _ = stream.set_nodelay(true);
                let keep_alive = TcpKeepalive::new()
                    .with_time(KEEP_ALIVE)
                    .with_interval(KEEP_ALIVE);
                let _ = SockRef::from(&stream).set_tcp_keepalive(&keep_alive);

                let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
                Ok((Box::new(stream), addr.to_string()))
            }
            Self::Unix(l, _) => {
                let (stream, _) = l.accept().await?;
                Ok((Box::new(stream), "@".to_owned()))
            }
        }
    }
}

/// The text of Go `net.OpError`. Go leaves the address out if it could not
/// resolve it.
pub fn op_error(op: &str, network: &str, addr: Option<&str>, err: &io::Error) -> io::Error {
    let text = match addr {
        Some(addr) => format!("{op} {network} {addr}: {err}"),
        None => format!("{op} {network}: {err}"),
    };
    io::Error::new(err.kind(), text)
}

/// The address of a Unix socket. Go answers `EINVAL` from the system call
/// `syscall` to a path that does not fit.
pub fn unix_sock_addr(path: &str, syscall: &str) -> io::Result<SockAddr> {
    // The same number on Linux and on macOS.
    const EINVAL: i32 = 22;

    // Go: a leading `@` is an abstract socket.
    let addr = match path.strip_prefix('@') {
        Some(name) if cfg!(target_os = "linux") => SockAddr::unix(format!("\0{name}")),
        _ => SockAddr::unix(path),
    };
    addr.map_err(|_| syscall_error(syscall, io::Error::from_raw_os_error(EINVAL)))
}

/// Opens a listening socket, with `SO_REUSEPORT` if `reuse` is set. Needs a
/// `tokio` runtime.
pub fn listen(network: &str, address: &str, reuse: bool) -> io::Result<Listener> {
    let unix = |ty| {
        listen_unix(address, ty, reuse)
            .map_err(|err| op_error("listen", network, Some(address), &err))
    };

    match network {
        "unix" => unix(Type::STREAM),
        "unixpacket" => unix(Type::SEQPACKET),
        _ => listen_tcp(network, address, reuse),
    }
}

fn new_socket(domain: Domain, ty: Type, reuse: bool) -> io::Result<Socket> {
    let socket = Socket::new(domain, ty, None).map_err(|err| syscall_error("socket", err))?;
    socket.set_nonblocking(true)?;
    if reuse {
        socket
            .set_reuse_port(true)
            .map_err(|err| syscall_error("setsockopt", err))?;
    }
    Ok(socket)
}

fn listen_unix(path: &str, ty: Type, reuse: bool) -> io::Result<Listener> {
    let addr = unix_sock_addr(path, "bind")?;

    let socket = new_socket(Domain::UNIX, ty, reuse)?;
    socket
        .bind(&addr)
        .map_err(|err| syscall_error("bind", err))?;
    let file = SocketFile::new(path);
    socket
        .listen(BACKLOG)
        .map_err(|err| syscall_error("listen", err))?;

    Ok(Listener::Unix(UnixListener::from_std(socket.into())?, file))
}

fn listen_tcp(network: &str, address: &str, reuse: bool) -> io::Result<Listener> {
    let resolved =
        resolve_tcp(network, address).map_err(|err| op_error("listen", network, None, &err))?;
    let chosen = resolved.listen_addr();
    let (addr, only_v6) = bind_addr(network, chosen);

    bind_tcp(addr, only_v6, reuse)
        .map_err(|err| op_error("listen", network, Some(&resolved.display(&chosen)), &err))
}

fn bind_tcp(addr: SocketAddr, only_v6: bool, reuse: bool) -> io::Result<Listener> {
    let socket = new_socket(Domain::for_address(addr), Type::STREAM, reuse)?;
    socket
        .set_reuse_address(true)
        .map_err(|err| syscall_error("setsockopt", err))?;
    if addr.is_ipv6() {
        socket
            .set_only_v6(only_v6)
            .map_err(|err| syscall_error("setsockopt", err))?;
    }
    socket
        .bind(&addr.into())
        .map_err(|err| syscall_error("bind", err))?;
    socket
        .listen(BACKLOG)
        .map_err(|err| syscall_error("listen", err))?;

    Ok(Listener::Tcp(TcpListener::from_std(socket.into())?))
}

/// A TCP address resolved by the rules of Go's `net`.
pub struct Resolved {
    /// In the order of the system resolver, without those that the network
    /// excludes. Never empty.
    pub addrs: Vec<SocketAddr>,
    /// The address had no host: `addrs` holds one unspecified address.
    wildcard: bool,
}

impl Resolved {
    /// The address that Go listens on: IPv4 if a name has both.
    fn listen_addr(&self) -> SocketAddr {
        *self
            .addrs
            .iter()
            .find(|addr| addr.is_ipv4())
            .unwrap_or(&self.addrs[0])
    }

    /// Go `TCPAddr.String` for one of `addrs`: `:8080` for an address without
    /// a host.
    pub fn display(&self, addr: &SocketAddr) -> String {
        if self.wildcard {
            format!(":{}", addr.port())
        } else {
            addr.to_string()
        }
    }
}

fn addr_error(addr: &str, msg: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("address {addr}: {msg}"),
    )
}

/// Go `parsePort` with `LookupPort`. Go asks the services database for a
/// port that is not a number; here every such port is unknown.
fn parse_port(network: &str, port: &str) -> io::Result<u16> {
    let negative = port.starts_with('-');
    let digits = port.strip_prefix(['+', '-']).unwrap_or(port);
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("lookup {network}/{port}: unknown port"),
        ));
    }

    let number = if digits.is_empty() {
        0
    } else {
        digits.parse().unwrap_or(u64::MAX)
    };
    if negative && number != 0 {
        return Err(addr_error(port, "invalid port"));
    }
    u16::try_from(number).map_err(|_| addr_error(port, "invalid port"))
}

/// Go `Resolver.internetAddrList` for the networks `tcp`, `tcp4` and `tcp6`.
/// The text of an error is the one of Go.
pub fn resolve_tcp(network: &str, address: &str) -> io::Result<Resolved> {
    let (host, port) = split_host_port(address).map_err(|msg| addr_error(address, msg))?;
    let port = parse_port(network, port)?;

    if host.is_empty() {
        // Go: one address without an IP, which the network does not filter.
        let ip: IpAddr = if network == "tcp6" {
            Ipv6Addr::UNSPECIFIED.into()
        } else {
            Ipv4Addr::UNSPECIFIED.into()
        };
        return Ok(Resolved {
            addrs: vec![(ip, port).into()],
            wildcard: true,
        });
    }

    let mut addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|err| io::Error::new(err.kind(), format!("lookup {host}: no such host")))?
        .collect();
    // Go takes an IPv4-mapped address for an IPv4 address.
    for addr in &mut addrs {
        addr.set_ip(addr.ip().to_canonical());
    }
    // Go issue 18806: a system can bind to `::` and not connect to it.
    if let [only] = addrs[..]
        && only.ip() == IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    {
        addrs.push((Ipv4Addr::UNSPECIFIED, port).into());
    }
    match network {
        "tcp4" => addrs.retain(SocketAddr::is_ipv4),
        "tcp6" => addrs.retain(SocketAddr::is_ipv6),
        _ => {}
    }
    if addrs.is_empty() {
        return Err(addr_error(host, "no suitable address found"));
    }

    Ok(Resolved {
        addrs,
        wildcard: false,
    })
}

/// The address to bind to, and whether an IPv6 socket is for IPv6 only.
fn bind_addr(network: &str, addr: SocketAddr) -> (SocketAddr, bool) {
    // One IPv6 socket serves both families, even for an explicit 0.0.0.0.
    if network == "tcp" && addr.ip().is_unspecified() && supports_ipv4_map() {
        return (
            (IpAddr::from(Ipv6Addr::UNSPECIFIED), addr.port()).into(),
            false,
        );
    }

    (addr, network == "tcp6")
}

/// Whether an IPv6 socket can serve IPv4 clients. It cannot if the system has
/// no IPv6, which is common in containers.
fn supports_ipv4_map() -> bool {
    let probe = || -> io::Result<()> {
        let socket = Socket::new(Domain::IPV6, Type::STREAM, None)?;
        socket.set_only_v6(false)?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST.to_ipv6_mapped(), 0));
        socket.bind(&addr.into())
    };

    probe().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(listener: &Listener) -> u16 {
        match listener.addr().unwrap() {
            Addr::Tcp(addr) => addr.port(),
            Addr::Unix(_) => unreachable!(),
        }
    }

    #[tokio::test]
    async fn reuse_port() {
        let first = listen("tcp", "127.0.0.1:0", true).unwrap();
        let address = format!("127.0.0.1:{}", port(&first));

        listen("tcp", &address, true).unwrap();
        assert!(listen("tcp", &address, false).is_err());
    }

    #[test]
    fn resolves_addresses() {
        let wildcard = if supports_ipv4_map() {
            "[::]:80"
        } else {
            "0.0.0.0:80"
        };

        for (network, address, expected) in [
            ("tcp", ":80", wildcard),
            ("tcp", "0.0.0.0:80", wildcard),
            ("tcp4", ":80", "0.0.0.0:80"),
            ("tcp6", ":80", "[::]:80"),
            ("tcp", "127.0.0.1:", "127.0.0.1:0"),
            ("tcp", "[::1]:80", "[::1]:80"),
            ("tcp6", "[::]:80", "[::]:80"),
            ("tcp4", "[::]:80", "0.0.0.0:80"),
            ("tcp", "[::ffff:127.0.0.1]:80", "127.0.0.1:80"),
            ("tcp4", "[::ffff:127.0.0.1]:80", "127.0.0.1:80"),
        ] {
            let resolved = resolve_tcp(network, address).unwrap();
            let (addr, only_v6) = bind_addr(network, resolved.listen_addr());
            assert_eq!(addr.to_string(), expected, "{network} {address}");
            assert_eq!(only_v6, network == "tcp6");
        }
    }

    // The texts are the ones of the Go binary, see bench/cli-diff.sh.
    #[test]
    fn address_errors_have_the_go_text() {
        for (network, address, expected) in [
            (
                "tcp",
                "127.0.0.1",
                "address 127.0.0.1: missing port in address",
            ),
            ("tcp", "[::1", "address [::1: missing ']' in address"),
            ("tcp", "::1:1", "address ::1:1: too many colons in address"),
            ("tcp", "127.0.0.1:65536", "address 65536: invalid port"),
            ("tcp", "127.0.0.1:-1", "address -1: invalid port"),
            ("tcp", "127.0.0.1:abc", "lookup tcp/abc: unknown port"),
            ("tcp4", "127.0.0.1:abc", "lookup tcp4/abc: unknown port"),
            ("tcp4", "[::1]:80", "address ::1: no suitable address found"),
            (
                "tcp6",
                "127.0.0.1:80",
                "address 127.0.0.1: no suitable address found",
            ),
        ] {
            let err = resolve_tcp(network, address).err().unwrap();
            assert_eq!(err.to_string(), expected, "{network} {address}");
        }

        let err = listen("tcp", "127.0.0.1:65536", false).err().unwrap();
        assert_eq!(err.to_string(), "listen tcp: address 65536: invalid port");
    }

    #[test]
    fn address_without_a_host_reads_as_in_go() {
        let resolved = resolve_tcp("tcp", ":80").unwrap();
        assert_eq!(resolved.display(&resolved.listen_addr()), ":80");

        let resolved = resolve_tcp("tcp", "0.0.0.0:+80").unwrap();
        assert_eq!(resolved.display(&resolved.listen_addr()), "0.0.0.0:80");
    }

    #[tokio::test]
    async fn long_socket_path_is_an_invalid_argument() {
        let path = format!("/tmp/{}", "a".repeat(145));

        let err = listen("unix", &path, false).err().unwrap();
        assert_eq!(
            err.to_string(),
            format!("listen unix {path}: bind: invalid argument")
        );
    }

    #[tokio::test]
    async fn bind_error_has_the_go_text() {
        let first = listen("tcp", "127.0.0.1:0", false).unwrap();
        let address = format!("127.0.0.1:{}", port(&first));

        let err = listen("tcp", &address, false).err().unwrap();
        assert_eq!(
            err.to_string(),
            format!("listen tcp {address}: bind: address already in use")
        );
    }
}
