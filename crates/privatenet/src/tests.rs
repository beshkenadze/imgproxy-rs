use super::*;

#[track_caller]
fn check(f: impl Fn(IpAddr) -> bool, cases: &[(&str, &str, bool)]) {
    for (name, ip, expected) in cases {
        assert_eq!(f(ip.parse().unwrap()), *expected, "{name}: {ip}");
    }
}

#[test]
fn is_private_cases() {
    check(
        is_private,
        &[
            ("RFC1918 10/8", "10.0.0.1", true),
            ("RFC1918 172.16/12", "172.16.0.1", true),
            ("RFC1918 192.168/16", "192.168.1.1", true),
            ("CGNAT start", "100.64.0.0", true),
            ("CGNAT middle", "100.64.0.1", true),
            ("CGNAT end", "100.127.255.255", true),
            ("Just before CGNAT", "100.63.255.255", false),
            ("Just after CGNAT", "100.128.0.0", false),
            ("Public 8.8.8.8", "8.8.8.8", false),
            ("Public 1.1.1.1", "1.1.1.1", false),
            ("IPv6 ULA fc00", "fc00::1", true),
            ("IPv6 ULA fd00", "fd00::1", true),
            ("IPv6 public 2001:4860::", "2001:4860::1", false),
            ("NAT64 local-use /96 10.77.0.10", "64:ff9b:1::a4d:a", true),
            ("NAT64 local-use /96 100.64.0.10", "64:ff9b:1::6440:a", true),
            (
                "NAT64 local-use /48 10.77.0.10",
                "64:ff9b:1:a4d:0:a00::",
                true,
            ),
            (
                "NAT64 local-use /56 192.168.1.1",
                "64:ff9b:1:c0:a8:101::",
                true,
            ),
            (
                "NAT64 local-use /64 172.16.0.1",
                "64:ff9b:1:0:ac:1000:100:0",
                true,
            ),
            ("NAT64 local-use /96 8.8.8.8", "64:ff9b:1::808:808", false),
            (
                "NAT64 local-use /48 8.8.8.8",
                "64:ff9b:1:808:8:800::",
                false,
            ),
            (
                "NAT64 local-use /96 203.0.113.10",
                "64:ff9b:1::cb00:710a",
                false,
            ),
            (
                "Not local-use 64ff:9b01::",
                "64ff:9b01:0:a00:0:100::",
                false,
            ),
        ],
    );
}

/// An embedded private address must be caught too.
#[test]
fn regression_combined() {
    check(
        is_private,
        &[
            ("IPv4-compatible 10.0.0.1", "::10.0.0.1", true),
            ("IPv4-compatible 100.64.0.1 (CGNAT)", "::100.64.0.1", true),
            ("6to4 192.168.0.1", "2002:c0a8:0001::", true),
            ("NAT64 well-known 172.16.0.1", "64:ff9b::172.16.0.1", true),
            (
                "NAT64 well-known 100.64.0.1 (CGNAT)",
                "64:ff9b::100.64.0.1",
                true,
            ),
            ("NAT64 local-use /96 10.77.0.10", "64:ff9b:1::a4d:a", true),
            (
                "NAT64 local-use /48 10.77.0.10",
                "64:ff9b:1:a4d:0:a00::",
                true,
            ),
            ("IPv4-compatible 8.8.8.8", "::8.8.8.8", false),
            ("6to4 1.1.1.1", "2002:0101:0101::", false),
            ("NAT64 well-known 8.8.8.8", "64:ff9b::8.8.8.8", false),
            ("Direct 10.0.0.1", "10.0.0.1", true),
            ("Direct 100.64.0.1 (CGNAT)", "100.64.0.1", true),
            ("Direct 8.8.8.8", "8.8.8.8", false),
        ],
    );
}

#[test]
fn is_loopback_cases() {
    check(
        is_loopback,
        &[
            ("IPv4 loopback 127.0.0.1", "127.0.0.1", true),
            ("IPv4 loopback 127.0.0.254", "127.0.0.254", true),
            ("IPv4 unspecified 0.0.0.0", "0.0.0.0", true),
            ("IPv4 public 8.8.8.8", "8.8.8.8", false),
            ("IPv4 private 10.0.0.1", "10.0.0.1", false),
            ("IPv6 loopback ::1", "::1", true),
            ("IPv6 unspecified ::", "::", true),
            ("IPv6 public 2001:4860::8888", "2001:4860::8888", false),
            ("IPv4-compatible loopback ::127.0.0.1", "::127.0.0.1", true),
            (
                "NAT64 local-use /96 loopback 127.0.0.1",
                "64:ff9b:1::7f00:1",
                true,
            ),
            (
                "NAT64 local-use /96 public 8.8.8.8",
                "64:ff9b:1::808:808",
                false,
            ),
        ],
    );
}

#[test]
fn is_link_local_cases() {
    check(
        is_link_local,
        &[
            ("IPv4 link-local 169.254.0.1", "169.254.0.1", true),
            ("IPv4 link-local 169.254.169.254", "169.254.169.254", true),
            ("IPv4 public 8.8.8.8", "8.8.8.8", false),
            ("IPv4 private 10.0.0.1", "10.0.0.1", false),
            ("IPv6 link-local fe80::1", "fe80::1", true),
            ("IPv6 public 2001:4860::8888", "2001:4860::8888", false),
            (
                "IPv4-compatible link-local ::169.254.0.1",
                "::169.254.0.1",
                true,
            ),
            (
                "NAT64 local-use /96 link-local 169.254.169.254",
                "64:ff9b:1::a9fe:a9fe",
                true,
            ),
            (
                "NAT64 local-use /96 public 8.8.8.8",
                "64:ff9b:1::808:808",
                false,
            ),
        ],
    );
}

/// Go sees an IPv4-mapped address as the IPv4 one.
#[test]
fn ipv4_mapped() {
    assert!(is_private("::ffff:10.0.0.1".parse().unwrap()));
    assert!(is_private("::ffff:100.64.0.1".parse().unwrap()));
    assert!(!is_private("::ffff:8.8.8.8".parse().unwrap()));
    assert!(is_loopback("::ffff:127.0.0.1".parse().unwrap()));
    assert!(is_loopback("::ffff:0.0.0.0".parse().unwrap()));
    assert!(is_link_local("::ffff:169.254.169.254".parse().unwrap()));
    assert_eq!(unwrap("::ffff:10.0.0.1".parse().unwrap()), None);
}

#[test]
fn link_local_multicast() {
    check(
        is_link_local,
        &[
            ("IPv4", "224.0.0.1", true),
            ("IPv4 other multicast", "224.0.1.1", false),
            ("IPv6", "ff02::1", true),
            ("IPv6 with flags", "ff12::1", true),
            ("IPv6 site-local", "ff05::1", false),
        ],
    );
}

#[test]
fn unwrap_cases() {
    for (name, ip, expected) in [
        ("IPv4 private", "10.0.0.1", None),
        ("IPv4 public", "8.8.8.8", None),
        ("IPv4-compatible private", "::10.0.0.1", Some("10.0.0.1")),
        ("IPv4-compatible public", "::8.8.8.8", Some("8.8.8.8")),
        ("IPv4-compatible loopback", "::127.0.0.1", Some("127.0.0.1")),
        ("6to4 private", "2002:0a00:0001::", Some("10.0.0.1")),
        ("6to4 public", "2002:0808:0808::", Some("8.8.8.8")),
        ("6to4 CGNAT", "2002:6440:0001::", Some("100.64.0.1")),
        (
            "NAT64 well-known private",
            "64:ff9b::10.0.0.1",
            Some("10.0.0.1"),
        ),
        (
            "NAT64 well-known public",
            "64:ff9b::8.8.8.8",
            Some("8.8.8.8"),
        ),
        (
            "NAT64 well-known CGNAT",
            "64:ff9b::100.64.0.1",
            Some("100.64.0.1"),
        ),
        // The embedding layout depends on the operator's prefix length, so the
        // check functions examine every layout instead.
        ("NAT64 local-use is not unwrapped", "64:ff9b:1::a4d:a", None),
        // IPv4 in the last 32 bits, each byte XORed with 0xFF.
        ("Teredo 10.0.0.1", "2001::f5ff:fffe", Some("10.0.0.1")),
        ("Teredo 8.8.8.8", "2001::f7f7:f7f7", Some("8.8.8.8")),
        ("ISATAP 0000:5EFE", "2001:db8::5efe:a00:1", Some("10.0.0.1")),
        (
            "ISATAP 0200:5EFE",
            "2001:db8::200:5efe:c0a8:101",
            Some("192.168.1.1"),
        ),
        ("Regular IPv6 public address", "2001:4860:4860::8888", None),
        ("IPv6 ULA private", "fc00::1", None),
    ] {
        assert_eq!(
            unwrap(ip.parse().unwrap()),
            expected.map(|ip| ip.parse().unwrap()),
            "{name}: {ip}"
        );
    }
}
