use std::fmt::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use imgproxy_env::Env;
use imgproxy_monitoring_stats::Stats;
use imgproxy_vips::stats as vips_stats;
use tokio::net::UdpSocket;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::settings::parse_bool;

/// The optimal size of a datagram for the network.
const MAX_DATAGRAM: usize = 1432;

/// The variables that add a tag to every metric.
const ENV_TAGS: [(&str, &str); 4] = [
    ("DD_ENTITY_ID", "dd.internal.entity_id"),
    ("DD_ENV", "env"),
    ("DD_SERVICE", "service"),
    ("DD_VERSION", "version"),
];

/// A client of DogStatsD.
pub(crate) struct Client {
    socket: UdpSocket,
    /// The type, the tags and the other fields of a metric.
    suffix: String,
}

impl Client {
    pub(crate) async fn new(
        host: &str,
        port: i64,
        service: &str,
        container_id: Option<&str>,
        env: &Env,
    ) -> std::io::Result<Self> {
        let port = u16::try_from(port)
            .map_err(|_| std::io::Error::other(format!("address {port}: invalid port")))?;
        let addresses = tokio::net::lookup_host((host, port)).await?;
        let address = prefer_ipv4(addresses.collect())
            .ok_or_else(|| std::io::Error::other(format!("lookup {host}: no such host")))?;
        let any = if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = UdpSocket::bind(any).await?;
        socket.connect(address).await?;

        Ok(Self {
            socket,
            suffix: suffix(service, container_id, env),
        })
    }

    /// Reports the metrics until `stop`.
    pub(crate) async fn run(self, stats: Arc<Stats>, interval: Duration, stop: CancellationToken) {
        let mut tick = tokio::time::interval(interval);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // The first tick is immediate.
        tick.tick().await;

        while stop.run_until_cancelled(tick.tick()).await.is_some() {
            for datagram in datagrams(&gauges(&stats), &self.suffix) {
                let _ = self.socket.send(datagram.as_bytes()).await;
            }
        }
    }
}

/// Go `net.Dial("udp", ...)` takes the first IPv4 address of a name, if any.
fn prefer_ipv4(addresses: Vec<SocketAddr>) -> Option<SocketAddr> {
    addresses.into_iter().min_by_key(SocketAddr::is_ipv6)
}

fn gauges(stats: &Stats) -> [(&'static str, f64); 7] {
    [
        ("imgproxy.workers", stats.workers_number as f64),
        (
            "imgproxy.requests_in_progress",
            stats.requests_in_progress(),
        ),
        ("imgproxy.images_in_progress", stats.images_in_progress()),
        ("imgproxy.workers_utilization", stats.workers_utilization()),
        ("imgproxy.vips.memory", vips_stats::memory()),
        ("imgproxy.vips.max_memory", vips_stats::memory_highwater()),
        ("imgproxy.vips.allocs", vips_stats::allocs()),
    ]
}

/// As in Go, a line that is longer than a datagram is lost.
fn datagrams(gauges: &[(&str, f64)], suffix: &str) -> Vec<String> {
    let mut res = Vec::<String>::new();
    for (name, value) in gauges {
        let line = format!("{name}:{value}{suffix}\n");
        if line.len() > MAX_DATAGRAM {
            continue;
        }
        match res.last_mut() {
            Some(last) if last.len() + line.len() <= MAX_DATAGRAM => {
                last.push_str(&line);
            }
            _ => res.push(line),
        }
    }
    res
}

fn suffix(service: &str, container_id: Option<&str>, env: &Env) -> String {
    let get = |name: &str| env.get(name).filter(|value| !value.is_empty());

    let mut s = format!("|g|#service:{service},version:{}", imgproxy_base::VERSION);
    for (name, tag) in ENV_TAGS {
        if let Some(value) = get(name) {
            let _ = write!(s, ",{tag}:{value}");
        }
    }
    s.retain(|c| c != '\n');

    let detect_origin = get("DD_ORIGIN_DETECTION_ENABLED").and_then(parse_bool);
    // Go loses the external environment (`|e:`) of the gauges on the way.
    if detect_origin.unwrap_or(true)
        && let Some(id) = container_id
    {
        let _ = write!(s, "|c:{id}");
    }

    let cardinality = ["DD_CARDINALITY", "DATADOG_CARDINALITY"]
        .into_iter()
        .filter_map(get)
        .map(str::to_lowercase)
        .find(|value| matches!(&**value, "none" | "low" | "orchestrator" | "high"));
    if let Some(cardinality) = cardinality {
        let _ = write!(s, "|card:{cardinality}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_suffix() {
        let version = imgproxy_base::VERSION;
        assert_eq!(
            suffix("s", Some("in-1"), &Env::default()),
            format!("|g|#service:s,version:{version}|c:in-1")
        );

        let mut env = Env::from_pairs([
            ("DD_EXTERNAL_ENV", "it-|false\n"),
            ("DD_CARDINALITY", "bad"),
            ("DATADOG_CARDINALITY", "HIGH"),
        ]);
        assert_eq!(
            suffix("s", None, &env),
            format!("|g|#service:s,version:{version}|card:high")
        );
        env.insert("DD_ORIGIN_DETECTION_ENABLED", "false");
        assert_eq!(
            suffix("s", Some("id"), &env),
            format!("|g|#service:s,version:{version}|card:high")
        );
    }

    #[test]
    fn splits_datagrams() {
        let gauges = [("a", 0.5), ("b", 25.0), ("c", 1.0)];
        assert_eq!(datagrams(&gauges, "|g"), ["a:0.5|g\nb:25|g\nc:1|g\n"]);

        let got = datagrams(&gauges, &"x".repeat(600));
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|d| d.len() <= MAX_DATAGRAM));
        assert!(datagrams(&gauges, &"x".repeat(2000)).is_empty());
        let gauges = [("a", 1.0), ("a.longer.name", 1.0), ("b", 1.0)];
        assert_eq!(datagrams(&gauges, &"x".repeat(1420)).len(), 2);
    }

    /// Go `net.ResolveUDPAddr`.
    #[tokio::test]
    async fn rejects_invalid_port() {
        for port in [-1, 65536] {
            let env = Env::default();
            let client = Client::new("127.0.0.1", port, "s", None, &env).await;
            assert_eq!(
                client.err().unwrap().to_string(),
                format!("address {port}: invalid port")
            );
        }
    }

    #[test]
    fn prefers_ipv4() {
        let parse = |s: &str| s.parse::<SocketAddr>().unwrap();
        let (v6, a, b) = (parse("[::1]:1"), parse("127.0.0.1:1"), parse("127.0.0.2:1"));
        assert_eq!(prefer_ipv4(vec![v6, a, b]), Some(a));
        assert_eq!(prefer_ipv4(vec![v6]), Some(v6));
        assert_eq!(prefer_ipv4(Vec::new()), None);
    }
}
