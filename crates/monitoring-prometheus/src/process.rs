//! The metrics of the Go process collector, from `/proc`.

use std::fs;

use crate::metrics::{Family, Kind, Sample};

/// Go `procfs` hardcodes `USER_HZ`, too: it is 100 on every Linux platform.
const USER_HZ: f64 = 100.0;

pub(crate) fn families() -> Vec<Family> {
    let mut families = Vec::new();
    let mut add = |name: &str, help, kind, value: Option<f64>| {
        if let Some(value) = value {
            families.push(Family {
                name: format!("process_{name}"),
                help,
                kind,
                samples: Sample::value(value),
            });
        }
    };

    let read = |path: &str| fs::read_to_string(path).unwrap_or_default();

    let stat = Stat::parse(&read("/proc/self/stat"));
    add(
        "cpu_seconds_total",
        "Total user and system CPU time spent in seconds.",
        Kind::Counter,
        stat.as_ref().map(|s| s.cpu_seconds),
    );
    add(
        "virtual_memory_bytes",
        "Virtual memory size in bytes.",
        Kind::Gauge,
        stat.as_ref().map(|s| s.virtual_memory),
    );
    add(
        "resident_memory_bytes",
        "Resident memory size in bytes.",
        Kind::Gauge,
        resident_memory(&read("/proc/self/status")),
    );
    add(
        "start_time_seconds",
        "Start time of the process since unix epoch in seconds.",
        Kind::Gauge,
        stat.zip(boot_time(&read("/proc/stat")))
            .map(|(s, boot_time)| boot_time + s.start_seconds),
    );

    add(
        "open_fds",
        "Number of open file descriptors.",
        Kind::Gauge,
        fs::metadata("/proc/self/fd").ok().and_then(|dir| {
            open_fds(dir.len(), || {
                Some(fs::read_dir("/proc/self/fd").ok()?.count())
            })
        }),
    );

    let limits = read("/proc/self/limits");
    add(
        "max_fds",
        "Maximum number of open file descriptors.",
        Kind::Gauge,
        soft_limit(&limits, "Max open files"),
    );
    add(
        "virtual_memory_max_bytes",
        "Maximum amount of virtual memory available in bytes.",
        Kind::Gauge,
        soft_limit(&limits, "Max address space"),
    );

    let netstat = read("/proc/self/net/netstat");
    let octets = |name| (!netstat.is_empty()).then(|| ip_ext(&netstat, name).unwrap_or(0.0));
    add(
        "network_receive_bytes_total",
        "Number of bytes received by the process over the network.",
        Kind::Counter,
        octets("InOctets"),
    );
    add(
        "network_transmit_bytes_total",
        "Number of bytes sent by the process over the network.",
        Kind::Counter,
        octets("OutOctets"),
    );

    families
}

/// Since Linux 6.2 the size of the directory is the number of its entries.
fn open_fds(dir_size: u64, count: impl FnOnce() -> Option<usize>) -> Option<f64> {
    if dir_size > 0 {
        return Some(dir_size as f64);
    }
    count().map(|n| n as f64)
}

struct Stat {
    cpu_seconds: f64,
    virtual_memory: f64,
    /// Since the boot.
    start_seconds: f64,
}

impl Stat {
    fn parse(stat: &str) -> Option<Self> {
        // The second field is the file name, which can contain anything.
        let (_, rest) = stat.rsplit_once(')')?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // `rest` starts with field 3 of proc(5).
        let field = |n: usize| fields.get(n - 3)?.parse::<f64>().ok();

        Some(Self {
            cpu_seconds: (field(14)? + field(15)?) / USER_HZ,
            virtual_memory: field(23)?,
            start_seconds: field(22)? / USER_HZ,
        })
    }
}

fn boot_time(stat: &str) -> Option<f64> {
    stat.lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

fn resident_memory(status: &str) -> Option<f64> {
    let kib: f64 = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .trim()
        .strip_suffix("kB")?
        .trim()
        .parse()
        .ok()?;
    Some(kib * 1024.0)
}

fn soft_limit(limits: &str, name: &str) -> Option<f64> {
    let value = limits
        .lines()
        .find_map(|line| line.strip_prefix(name))?
        .split_whitespace()
        .next()?;

    if value == "unlimited" {
        Some(u64::MAX as f64)
    } else {
        value.parse().ok()
    }
}

fn ip_ext(netstat: &str, name: &str) -> Option<f64> {
    let mut lines = netstat
        .lines()
        .filter_map(|line| line.strip_prefix("IpExt:"));
    let position = lines.next()?.split_whitespace().position(|n| n == name)?;
    lines.next()?.split_whitespace().nth(position)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_files() {
        let stat = Stat::parse(
            "26231 (a ) b) R 5392 7446 5392 34835 7446 4218880 32533 309516 26 82 1677 44 158 99 \
             20 0 1 0 82375 56274944 1981 18446744073709551615 4194304 6294284 0 0 0 0 0 0",
        )
        .unwrap();
        assert_eq!(stat.cpu_seconds, 17.21);
        assert_eq!(stat.virtual_memory, 56_274_944.0);
        assert_eq!(stat.start_seconds, 823.75);

        assert_eq!(
            boot_time("cpu  1 2\nbtime 1418183276\nprocesses 5\n"),
            Some(1_418_183_276.0)
        );
        assert_eq!(
            resident_memory("VmSize:\t 9 kB\nVmRSS:\t    1024 kB\n"),
            Some(1_048_576.0)
        );

        let limits = "Limit                     Soft Limit           Hard Limit           Units     \n\
                      Max open files            2048                 4096                 files     \n\
                      Max address space         unlimited            unlimited            bytes     \n";
        assert_eq!(soft_limit(limits, "Max open files"), Some(2048.0));
        assert_eq!(
            soft_limit(limits, "Max address space"),
            Some(18_446_744_073_709_551_615.0)
        );

        let netstat =
            "TcpExt: A B\nTcpExt: 1 2\nIpExt: InNoRoutes InOctets OutOctets\nIpExt: 0 30 40\n";
        assert_eq!(ip_ext(netstat, "InOctets"), Some(30.0));
        assert_eq!(ip_ext(netstat, "OutOctets"), Some(40.0));
        assert_eq!(ip_ext(netstat, "Missing"), None);
    }

    #[test]
    fn counts_descriptors_like_procfs() {
        assert_eq!(open_fds(7, || Some(8)), Some(7.0));
        assert_eq!(open_fds(0, || Some(8)), Some(8.0));
        assert_eq!(open_fds(0, || None), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collects_all_families() {
        assert_eq!(families().len(), 9);
    }
}
