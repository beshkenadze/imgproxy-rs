//! Compares the metrics server with what the Go backend served in the same
//! scenario; `testdata/generator` recorded that.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use flate2::read::GzDecoder;
use http::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, VARY};
use http::{HeaderMap, Request};
use http_body_util::{BodyExt, Empty};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use imgproxy_monitoring_prometheus::{Config, Prometheus};
use imgproxy_monitoring_stats::Stats;
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

async fn get(addr: &str, query: &str, accept: &str, encoding: &str) -> (HeaderMap, String) {
    let stream = TcpStream::connect(addr).await.unwrap();
    let (mut sender, conn) = http1::handshake(TokioIo::new(stream)).await.unwrap();
    tokio::spawn(conn);

    let mut req = Request::get(format!("/metrics{query}")).header(ACCEPT_ENCODING, encoding);
    if !accept.is_empty() {
        req = req.header(ACCEPT, accept);
    }
    let res = sender
        .send_request(req.body(Empty::<&[u8]>::new()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), 200);

    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let body = if headers.contains_key(CONTENT_ENCODING) {
        let mut text = String::new();
        GzDecoder::new(&body[..]).read_to_string(&mut text).unwrap();
        text
    } else {
        String::from_utf8(body.to_vec()).unwrap()
    };
    (headers, body)
}

/// What the generator does to the output of Go.
fn normalize(body: &str) -> String {
    body.lines()
        .filter(|line| {
            let name = line
                .trim_start_matches("# HELP ")
                .trim_start_matches("# TYPE ");
            !name.starts_with("process_")
        })
        .map(|line| {
            let changes = !line.starts_with('#')
                && (line.contains("_seconds_sum")
                    || line.contains("_seconds__sum")
                    || line.contains("vips_"));
            match line.rsplit_once(' ') {
                Some((series, _)) if changes => format!("{series} X\n"),
                _ => format!("{line}\n"),
            }
        })
        .collect()
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/testdata/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[tokio::test]
async fn serves_what_go_serves() {
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = probe.local_addr().unwrap().to_string();
    drop(probe);

    let stats = Arc::new(Stats::new(4));
    let config = Config {
        bind: addr.clone(),
        namespace: "img-proxy".to_owned(),
    };
    let p = Prometheus::new(&config, Arc::clone(&stats))
        .unwrap()
        .unwrap();

    for status in [200, 200, 404, 304] {
        let _request = p.start_request();
        p.write_header(status);
    }
    drop(p.start_request());

    for name in ["Queue", "Downloading image", "Queue"] {
        drop(p.start_span(name));
    }
    p.send_error("timeout");
    p.send_error("a \"b\"\\\n");
    stats.inc_requests_in_progress();
    stats.inc_images_in_progress();

    let cancel = CancellationToken::new();
    p.start_server(cancel.clone()).unwrap();

    let http: Value = serde_json::from_str(&fixture("http.json")).unwrap();
    let mut responses = http["responses"].as_array().unwrap().iter();
    let check_headers = |got: &HeaderMap, want: &Value| {
        let header = |name| got.get(name).map_or("", |v| v.to_str().unwrap());
        assert_eq!(header(CONTENT_TYPE), want["content_type"], "{want}");
        assert_eq!(header(CONTENT_ENCODING), want["content_encoding"], "{want}");
        let vary: Vec<&str> = got
            .get_all(VARY)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(serde_json::json!(vary), want["vary"]);
    };

    for scheme in ["underscores", "allow-utf-8", "dots", "values"] {
        let want = responses.next().unwrap();
        let (headers, body) = get(&addr, "", want["accept"].as_str().unwrap(), "identity").await;
        check_headers(&headers, want);
        let want = fixture(&format!("metrics-{scheme}.txt"));
        for (got, want) in normalize(&body).lines().zip(want.lines()) {
            assert_eq!(got, want, "{scheme}");
        }
        assert_eq!(normalize(&body), want);
    }

    let query = "?name[]=img-proxy_workers&name[]=img-proxy_errors_total";
    let (_, body) = get(&addr, query, "", "identity").await;
    assert_eq!(body, fixture("metrics-filtered.txt"));

    for want in responses {
        let accept = want["accept"].as_str().unwrap();
        let encoding = want["accept_encoding"].as_str().unwrap();
        let (headers, body) = get(&addr, "", accept, encoding).await;
        check_headers(&headers, want);
        assert!(body.starts_with("# HELP "), "{want}");
    }

    assert!(!cancel.is_cancelled());
}

/// The only blocking thread is busy, so a scrape has to wait for it.
#[test]
fn collects_on_a_blocking_thread() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = probe.local_addr().unwrap().to_string();
        drop(probe);
        let config = Config {
            bind: bind.clone(),
            ..Config::default()
        };
        let p = Prometheus::new(&config, Arc::default()).unwrap().unwrap();
        p.start_server(CancellationToken::new()).unwrap();

        let (release, released) = std::sync::mpsc::channel::<()>();
        tokio::task::spawn_blocking(move || released.recv());
        let mut scrape = std::pin::pin!(get(&bind, "", "", "identity"));
        let early = tokio::time::timeout(Duration::from_millis(300), &mut scrape).await;
        assert!(early.is_err());

        release.send(()).unwrap();
        let (_, body) = tokio::time::timeout(Duration::from_secs(10), scrape)
            .await
            .unwrap();
        assert!(body.contains("workers"));
    });
}

#[tokio::test]
async fn reports_a_busy_address() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bind = listener.local_addr().unwrap().to_string();
    let config = Config {
        bind: bind.clone(),
        ..Config::default()
    };
    let p = Prometheus::new(&config, Arc::default()).unwrap().unwrap();

    let err = p
        .start_server(CancellationToken::new())
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with(&format!(
            "can't start Prometheus metrics server: listen tcp {bind}: "
        )),
        "{err}"
    );
}

#[test]
fn is_off_without_an_address() {
    assert!(
        Prometheus::new(&Config::default(), Arc::default())
            .unwrap()
            .is_none()
    );
}
