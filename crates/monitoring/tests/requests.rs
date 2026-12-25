//! The status codes that the backends see.

use std::sync::Arc;

use http::{Method, Request};
use http_body_util::{BodyExt, Empty};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use imgproxy_env::Env;
use imgproxy_meta::Meta;
use imgproxy_monitoring::{Config, Monitoring};
use imgproxy_responsewriter::{Factory, WriteDeadline, Writer, new_response};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// Runs one request and returns the lines with the metric.
async fn status_codes(
    bind: &str,
    m: &Monitoring,
    respond: impl AsyncFnOnce(&mut Writer),
) -> String {
    let (http, response) = new_response(
        &Method::GET,
        WriteDeadline::default(),
        CancellationToken::new(),
    );
    let factory = Factory::new(&Default::default(), &Env::default()).unwrap();
    let mut rw = factory.new_writer(http);

    let ctx = Meta::background().new_context(None);
    let (_, span) = m.start_request(&ctx, &mut rw, &Request::new(()), "/", "");
    respond(&mut rw).await;
    drop((span, response));

    let stream = TcpStream::connect(bind).await.unwrap();
    let (mut sender, conn) = http1::handshake(TokioIo::new(stream)).await.unwrap();
    tokio::spawn(conn);
    let res = sender
        .send_request(Request::new(Empty::<&[u8]>::new()))
        .await
        .unwrap();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("\nrequests_total "), "{text}");
    text.lines()
        .filter(|line| line.starts_with("status_codes_total"))
        .collect()
}

#[tokio::test]
async fn implicit_status_is_not_counted() {
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bind = probe.local_addr().unwrap().to_string();
    drop(probe);
    let env = Env::from_pairs([("IMGPROXY_PROMETHEUS_BIND", &*bind)]);
    let config = Config::load_from_env(&env).unwrap();
    let m = Arc::new(
        Monitoring::new(&CancellationToken::new(), &config, 1, &env)
            .await
            .unwrap(),
    );
    m.start_prometheus(CancellationToken::new()).unwrap();

    let codes = status_codes(&bind, &m, async |rw| {
        let _ = rw.write("body").await;
    });
    assert_eq!(codes.await, "");

    let codes = status_codes(&bind, &m, async |rw| {
        rw.write_header(404);
        let _ = rw.write("body").await;
    });
    assert_eq!(codes.await, r#"status_codes_total{status="404"} 1"#);
}
