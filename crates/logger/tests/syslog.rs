//! The global logger with syslog. One test, because the state belongs to the
//! process.

use std::net::UdpSocket;
use std::time::Duration;

use imgproxy_env::Env;
use imgproxy_logger::{self as logger, Config, Level};

#[test]
fn log_lines_go_to_syslog() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let addr = server.local_addr().unwrap().to_string();

    let config = Config::load_from_env(&Env::from_pairs([
        ("IMGPROXY_LOG_FORMAT", "structured"),
        ("IMGPROXY_SYSLOG_ENABLE", "true"),
        ("IMGPROXY_SYSLOG_LEVEL", "warn"),
        ("IMGPROXY_SYSLOG_NETWORK", "udp"),
        ("IMGPROXY_SYSLOG_ADDRESS", &addr),
        ("IMGPROXY_SYSLOG_TAG", "tag"),
    ]))
    .unwrap();
    logger::init(config).unwrap();

    logger::log(Level::Info, "too low", vec![]);
    logger::log(Level::Critical, "from log", vec![]);
    tracing::warn!(target: "imgproxy_test", "from tracing");

    let receive = || {
        let mut buf = [0; 1024];
        let n = server.recv(&mut buf).unwrap();
        String::from_utf8(buf[..n].to_vec()).unwrap()
    };
    for (priority, message) in [("<3>", "from log"), ("<4>", "from tracing")] {
        let line = receive();
        assert!(line.starts_with(priority), "{line}");
        assert!(line.contains(" tag[") && line.contains(message), "{line}");
        assert!(line.ends_with('\n') && !line.ends_with("\n\n"), "{line:?}");
    }

    let config = Config::load_from_env(&Env::from_pairs([
        ("IMGPROXY_SYSLOG_ENABLE", "true"),
        ("IMGPROXY_SYSLOG_NETWORK", "unixpacket"),
        ("IMGPROXY_SYSLOG_ADDRESS", "/nonexistent"),
    ]))
    .unwrap();
    let err = logger::init(config).unwrap_err().to_string();
    assert!(
        err.starts_with("unable to connect to syslog daemon: ") && err.contains("unixpacket"),
        "{err}"
    );
}
