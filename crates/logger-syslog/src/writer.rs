//! The client of Go `log/syslog`.

use std::io::{self, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::process;
use std::sync::{Mutex, PoisonError};

use imgproxy_base::errctx::{Error, Result};
use jiff::ZonedDateTime;

const LOCAL_PATHS: [&str; 3] = ["/dev/log", "/var/run/syslog", "/var/run/log"];

/// The facility is always 0, as in Go, so this is the whole priority.
#[derive(Clone, Copy)]
pub(crate) enum Severity {
    Error = 3,
    Warning = 4,
    Info = 6,
    Debug = 7,
}

enum Socket {
    Tcp(TcpStream),
    Udp(UdpSocket),
    Unix(UnixStream),
    UnixDatagram(UnixDatagram),
}

impl Socket {
    fn dial(network: &str, addr: &str) -> io::Result<Self> {
        match network {
            "" => LOCAL_PATHS
                .iter()
                .find_map(|path| unix_datagram(path).ok())
                .or_else(|| {
                    LOCAL_PATHS
                        .iter()
                        .find_map(|path| UnixStream::connect(path).map(Self::Unix).ok())
                })
                .ok_or_else(|| io::Error::other("Unix syslog delivery error")),
            "tcp" | "tcp4" | "tcp6" => {
                TcpStream::connect(&resolve(network, addr)?[..]).map(Self::Tcp)
            }
            "udp" | "udp4" | "udp6" => {
                let addrs = resolve(network, addr)?;
                let local: SocketAddr = if addrs[0].is_ipv4() {
                    (Ipv4Addr::UNSPECIFIED, 0).into()
                } else {
                    (Ipv6Addr::UNSPECIFIED, 0).into()
                };
                let socket = UdpSocket::bind(local)?;
                socket.connect(addrs[0])?;
                Ok(Self::Udp(socket))
            }
            "unix" => UnixStream::connect(addr).map(Self::Unix),
            "unixgram" => unix_datagram(addr),
            // Go also takes `unixpacket` and `ip:<protocol>`, which the standard
            // library does not have.
            _ => Err(io::Error::other(format!(
                "dial {network}: unknown network {network}"
            ))),
        }
    }

    fn is_local(&self) -> bool {
        matches!(self, Self::Unix(_) | Self::UnixDatagram(_))
    }

    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.write_all(message),
            Self::Unix(stream) => stream.write_all(message),
            Self::Udp(socket) => socket.send(message).map(drop),
            Self::UnixDatagram(socket) => socket.send(message).map(drop),
        }
    }
}

fn unix_datagram(path: &str) -> io::Result<Socket> {
    let socket = UnixDatagram::unbound()?;
    socket.connect(path)?;
    Ok(Socket::UnixDatagram(socket))
}

/// The addresses of the family that the network asks for. At least one.
fn resolve(network: &str, addr: &str) -> io::Result<Vec<SocketAddr>> {
    // Go takes a missing host as the local one.
    let candidates: Vec<SocketAddr> = match addr.strip_prefix(':') {
        Some(port) => {
            let port = port
                .parse()
                .map_err(|_| io::Error::other(format!("address {addr}: invalid port")))?;
            vec![
                (Ipv4Addr::LOCALHOST, port).into(),
                (Ipv6Addr::LOCALHOST, port).into(),
            ]
        }
        None => addr.to_socket_addrs()?.collect(),
    };

    let mut addrs: Vec<_> = candidates
        .into_iter()
        .filter(|addr| match network.as_bytes().last() {
            Some(b'4') => addr.is_ipv4(),
            Some(b'6') => addr.is_ipv6(),
            _ => true,
        })
        .collect();
    // Go tries IPv4 first for UDP.
    if network == "udp" {
        addrs.sort_by_key(SocketAddr::is_ipv6);
    }

    if addrs.is_empty() {
        return Err(io::Error::other(format!(
            "address {addr}: no suitable address found"
        )));
    }
    Ok(addrs)
}

pub(crate) struct Writer {
    network: String,
    addr: String,
    tag: String,
    hostname: String,
    /// `None` after a failed attempt to connect again.
    socket: Mutex<Option<Socket>>,
}

impl Writer {
    pub(crate) fn dial(network: &str, addr: &str, tag: &str) -> Result<Self> {
        let tag = if tag.is_empty() {
            std::env::args().next().unwrap_or_default()
        } else {
            tag.to_owned()
        };

        Ok(Self {
            socket: Mutex::new(Some(Socket::dial(network, addr).map_err(Error::from)?)),
            network: network.to_owned(),
            addr: addr.to_owned(),
            tag,
            hostname: rustix::system::uname()
                .nodename()
                .to_string_lossy()
                .into_owned(),
        })
    }

    /// Connects again and repeats once if the message cannot be sent.
    pub(crate) fn write(&self, severity: Severity, message: &[u8]) -> Result<()> {
        let mut socket = self.socket.lock().unwrap_or_else(PoisonError::into_inner);

        if let Some(socket) = &mut *socket
            && socket.send(&self.format(socket, severity, message)).is_ok()
        {
            return Ok(());
        }

        *socket = None;
        let socket = socket.insert(Socket::dial(&self.network, &self.addr)?);
        socket.send(&self.format(socket, severity, message))?;
        Ok(())
    }

    fn format(&self, socket: &Socket, severity: Severity, message: &[u8]) -> Vec<u8> {
        let now = ZonedDateTime::now();
        let priority = severity as u8;
        let (tag, pid) = (&self.tag, process::id());

        let mut line = if socket.is_local() {
            format!(
                "<{priority}>{} {tag}[{pid}]: ",
                now.strftime("%b %e %H:%M:%S")
            )
        } else {
            let zone = if now.offset().is_zero() { "Z" } else { "%:z" };
            let time = now
                .strftime(&format!("%Y-%m-%dT%H:%M:%S{zone}"))
                .to_string();
            format!("<{priority}>{time} {} {tag}[{pid}]: ", self.hostname)
        }
        .into_bytes();

        line.extend_from_slice(message);
        if !message.ends_with(b"\n") {
            line.push(b'\n');
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    use super::*;
    use crate::{Config, Hook, Level};

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn hook(network: &str, addr: &str, level: Level) -> Hook {
        Hook::new(&Config {
            enabled: true,
            level,
            network: network.to_owned(),
            addr: addr.to_owned(),
            tag: "tag".to_owned(),
        })
        .unwrap()
        .unwrap()
    }

    /// Checks everything around the time, which it returns.
    fn time_of(line: &str, priority: u8, hostname: Option<&str>, message: &str) -> String {
        let suffix = format!(
            "{} tag[{}]: {message}\n",
            hostname.map(|h| format!(" {h}")).unwrap_or_default(),
            process::id()
        );
        line.strip_prefix(&format!("<{priority}>"))
            .and_then(|line| line.strip_suffix(&suffix))
            .unwrap_or_else(|| panic!("{line:?}"))
            .to_owned()
    }

    fn receive_udp(socket: &UdpSocket) -> String {
        let mut buf = [0; 1024];
        let n = socket.recv(&mut buf).unwrap();
        String::from_utf8(buf[..n].to_vec()).unwrap()
    }

    #[test]
    fn udp() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(TIMEOUT)).unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let uname = rustix::system::uname();
        let hostname = uname.nodename().to_str().unwrap();

        for network in ["udp", "udp4"] {
            let hook = hook(network, &addr, Level::Debug);
            for (level, priority) in [
                (Level::Debug, 7),
                (Level::Info, 6),
                (Level::Warn, 4),
                (Level::Error, 3),
                (Level::Critical, 3),
            ] {
                hook.fire(level, b"hello\n").unwrap();
                let time = time_of(&receive_udp(&server), priority, Some(hostname), "hello");
                assert!(time.parse::<jiff::Timestamp>().is_ok(), "{time}");
            }
        }
    }

    fn read_line(stream: impl io::Read) -> String {
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        line
    }

    #[test]
    fn local_format() {
        let (server, client) = UnixStream::pair().unwrap();
        server.set_read_timeout(Some(TIMEOUT)).unwrap();
        let writer = Writer {
            network: "unix".to_owned(),
            addr: String::new(),
            tag: "tag".to_owned(),
            hostname: "host".to_owned(),
            socket: Mutex::new(Some(Socket::Unix(client))),
        };

        // The line feed is added.
        writer.write(Severity::Info, b"hello").unwrap();

        let time = time_of(&read_line(server), 6, None, "hello");
        assert_eq!(time.len(), "Jan _2 15:04:05".len(), "{time}");
    }

    #[test]
    fn tcp_connects_again() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let hook = hook("tcp4", &format!(":{port}"), Level::Info);

        hook.fire(Level::Error, b"first").unwrap();
        let (stream, _) = server.accept().unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let line = read_line(stream);
        assert!(
            line.starts_with("<3>") && line.ends_with(": first\n"),
            "{line}"
        );

        // The server closed the connection. As in Go, the first lines after that
        // can get lost before the system reports it.
        server.set_nonblocking(true).unwrap();
        let start = std::time::Instant::now();
        let stream = loop {
            hook.fire(Level::Info, b"next").unwrap();
            match server.accept() {
                Ok((stream, _)) => break stream,
                Err(_) => assert!(start.elapsed() < TIMEOUT, "no new connection"),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        assert!(read_line(stream).ends_with(": next\n"));
    }

    #[test]
    #[ignore = "binds unix sockets, which a sandbox can forbid"]
    fn unix_sockets() {
        let dir = tempfile::tempdir().unwrap();

        let path = dir.path().join("dgram");
        let server = UnixDatagram::bind(&path).unwrap();
        server.set_read_timeout(Some(TIMEOUT)).unwrap();
        hook("unixgram", path.to_str().unwrap(), Level::Info)
            .fire(Level::Info, b"hello")
            .unwrap();
        let mut buf = [0; 1024];
        let n = server.recv(&mut buf).unwrap();
        time_of(std::str::from_utf8(&buf[..n]).unwrap(), 6, None, "hello");

        let path = dir.path().join("stream");
        let server = UnixListener::bind(&path).unwrap();
        let hook = hook("unix", path.to_str().unwrap(), Level::Info);
        for message in ["first", "second"] {
            hook.fire(Level::Info, message.as_bytes()).unwrap();
            // The connection is closed after every line.
            let (stream, _) = server.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            time_of(&read_line(stream), 6, None, message);
        }
    }

    #[test]
    fn enabled() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();

        let warn = hook("udp", &addr, Level::Warn);
        assert!(!warn.enabled(Level::Info));
        assert!(warn.enabled(Level::Warn));
        assert!(warn.enabled(Level::Error));

        assert!(!hook("udp", &addr, Level::Critical).enabled(Level::Error));
    }

    #[test]
    fn dial_errors() {
        assert!(Hook::new(&Config::default()).unwrap().is_none());

        for network in ["unixpacket", "ip4:1", "bad"] {
            let err = Writer::dial(network, "addr", "tag").err().unwrap();
            assert!(err.to_string().contains(network), "{err}");
        }
    }
}
