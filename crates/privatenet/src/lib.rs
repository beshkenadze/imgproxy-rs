//! Port of the Go `privatenet` package: classifies IP addresses for SSRF
//! guards.
//!
//! On top of the standard checks it covers the RFC 6598 CGNAT range and IPv4
//! addresses embedded into IPv6 ones, so that a disallowed IPv4 address cannot
//! get through in an IPv6 form that doesn't look private on its own.
//!
//! The RFC 8215 NAT64 local-use prefix (64:ff9b:1::/48) is covered too, but
//! because its embedding layout depends on the operator's prefix length, every
//! RFC 6052 layout is checked instead of being unwrapped to a single address.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Reports whether `ip` is an RFC 1918 or RFC 4193 private address or falls
/// within the RFC 6598 CGNAT shared address space (100.64.0.0/10), including
/// via an embedded IPv4 address.
pub fn is_private(ip: IpAddr) -> bool {
    check_addr(ip, |ip| match ip {
        IpAddr::V4(ip) => ip.is_private() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64),
        IpAddr::V6(ip) => ip.is_unique_local(),
    })
}

/// Reports whether `ip` is a loopback or unspecified address, including via an
/// embedded IPv4 address.
pub fn is_loopback(ip: IpAddr) -> bool {
    check_addr(ip, |ip| ip.is_loopback() || ip.is_unspecified())
}

/// Reports whether `ip` is a link-local address (unicast or multicast),
/// including via an embedded IPv4 address.
pub fn is_link_local(ip: IpAddr) -> bool {
    check_addr(ip, |ip| match ip {
        // 224.0.0.0/24 is link-local multicast.
        IpAddr::V4(ip) => ip.is_link_local() || ip.octets()[..3] == [224, 0, 0],
        // ff02::/16 with any flags is link-local multicast.
        IpAddr::V6(ip) => ip.is_unicast_link_local() || ip.segments()[0] & 0xff0f == 0xff02,
    })
}

/// Returns the IPv4 address embedded in an IPv6 one, or `None` if there is
/// none or `ip` is an IPv4 (or IPv4-mapped) address.
///
/// RFC 8215 NAT64 local-use addresses are not unwrapped here: their layout is
/// ambiguous, so the check functions handle them.
///
/// Recognizes:
///   - RFC 4291 IPv4-compatible (`::a.b.c.d`)
///   - RFC 3056 6to4 (`2002::/16`): bits 16-47
///   - RFC 6052 NAT64 well-known (`64:ff9b::/96`): the last 32 bits
///   - RFC 4380 Teredo (`2001::/32`): the last 32 bits, inverted
///   - RFC 5214 ISATAP (interface ID `0000:5efe:a.b.c.d` or `0200:5efe:a.b.c.d`)
pub fn unwrap(ip: IpAddr) -> Option<Ipv4Addr> {
    let IpAddr::V6(ip) = ip.to_canonical() else {
        return None;
    };

    let o = ip.octets();
    let last = Ipv4Addr::new(o[12], o[13], o[14], o[15]);

    match ip.segments() {
        [0, 0, 0, 0, 0, 0, _, _] => Some(last),
        [0x2002, ..] => Some(Ipv4Addr::new(o[2], o[3], o[4], o[5])),
        [0x64, 0xff9b, 0, 0, 0, 0, _, _] => Some(last),
        [0x2001, 0, ..] => Some(!last),
        [_, _, _, _, 0 | 0x0200, 0x5efe, _, _] => Some(last),
        _ => None,
    }
}

/// Reports whether `check` matches `ip` or any IPv4 address embedded in it.
/// There is at most one embedding layer.
fn check_addr(ip: IpAddr, check: impl Fn(IpAddr) -> bool) -> bool {
    // Go treats IPv4-mapped addresses as IPv4 ones.
    let ip = ip.to_canonical();

    check(ip)
        || unwrap(ip).is_some_and(|ip| check(ip.into()))
        || matches!(ip, IpAddr::V6(ip) if nat64_local_use_candidates(ip).any(|ip| check(ip.into())))
}

/// Returns the IPv4 addresses embedded in an address from the RFC 8215
/// local-use prefix 64:ff9b:1::/48, read under every RFC 6052 §2.2 layout that
/// fits inside that /48. The address alone does not say which layout is in use,
/// so the caller must check every reading.
///
/// Readings in 0.0.0.0/8 are skipped: they are what the zero padding of a
/// different layout produces, and no translator forwards to that block.
fn nat64_local_use_candidates(ip: Ipv6Addr) -> impl Iterator<Item = Ipv4Addr> {
    let o = ip.octets();

    let readings = [
        [o[6], o[7], o[9], o[10]],    // /48: bits 48-63, u octet, bits 72-87
        [o[7], o[9], o[10], o[11]],   // /56: bits 56-63, u octet, bits 72-95
        [o[9], o[10], o[11], o[12]],  // /64: bits 72-103
        [o[12], o[13], o[14], o[15]], // /96: bits 96-127
    ];

    readings
        .into_iter()
        .filter(move |r| ip.segments()[..3] == [0x64, 0xff9b, 1] && r[0] != 0)
        .map(Ipv4Addr::from)
}

#[cfg(test)]
mod tests;
