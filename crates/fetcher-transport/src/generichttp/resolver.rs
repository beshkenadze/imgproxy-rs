use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use super::{Config, verify_ip};

/// All addresses of the host are disallowed; this is the first of them.
#[derive(Debug)]
pub(super) struct RejectedAddress(pub(super) IpAddr);

impl fmt::Display for RejectedAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "source address is not allowed: {}", self.0)
    }
}

impl std::error::Error for RejectedAddress {}

/// Resolves hosts to the allowed addresses only. The client connects to exactly
/// the addresses that it gets from here, so a second DNS answer cannot replace
/// a verified address.
pub(super) struct VerifyingResolver {
    config: Arc<Config>,
}

impl VerifyingResolver {
    pub(super) fn new(config: Arc<Config>) -> Self {
        Self { config }
    }
}

impl Resolve for VerifyingResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let config = self.config.clone();

        Box::pin(async move { Ok(filter(lookup(name.as_str()).await?, &config)?) })
    }
}

/// The client sets the port of the addresses.
#[cfg(not(test))]
async fn lookup(host: &str) -> std::io::Result<impl Iterator<Item = SocketAddr>> {
    tokio::net::lookup_host((host, 0)).await
}

/// The tests do not depend on DNS.
#[cfg(test)]
async fn lookup(host: &str) -> std::io::Result<impl Iterator<Item = SocketAddr>> {
    let ips: &[&str] = match host {
        "localhost" | "localhost." => &["::1", "127.0.0.1"],
        "mixed.test" => &["169.254.169.254", "127.0.0.1"],
        _ => return Err(std::io::Error::other("unknown host")),
    };
    Ok(ips.iter().map(|ip| SocketAddr::new(ip.parse().unwrap(), 0)))
}

/// The Go dialer checks an address right before it connects to it and goes on
/// to the next one if the check fails.
fn filter(
    addrs: impl Iterator<Item = SocketAddr>,
    config: &Config,
) -> Result<Addrs, RejectedAddress> {
    let (allowed, rejected): (Vec<_>, Vec<_>) =
        addrs.partition(|addr| verify_ip(addr.ip(), 0, config).is_ok());

    match rejected.first() {
        Some(addr) if allowed.is_empty() => Err(RejectedAddress(addr.ip())),
        _ => Ok(Box::new(allowed.into_iter())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allowed_addresses_are_returned() {
        let config = Config::default();
        let addrs = |list: &[&str]| -> Vec<SocketAddr> {
            list.iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 0))
                .collect()
        };

        let mixed = addrs(&["127.0.0.1", "8.8.8.8", "::1", "10.0.0.1"]);
        let allowed: Vec<_> = filter(mixed.into_iter(), &config).unwrap().collect();
        assert_eq!(allowed, addrs(&["8.8.8.8", "10.0.0.1"]));

        let bad = addrs(&["169.254.169.254", "127.0.0.1"]);
        let err = filter(bad.into_iter(), &config).err().unwrap();
        assert_eq!(err.0.to_string(), "169.254.169.254");
    }
}
