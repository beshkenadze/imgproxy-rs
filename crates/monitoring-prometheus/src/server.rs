//! Go `promhttp.Handler` and the server around it.

use std::collections::HashSet;
use std::io::{self, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use http::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, VARY};
use http::{HeaderMap, HeaderName, HeaderValue, Request, Response};
use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::task::spawn_blocking;

use crate::Metrics;
use crate::text::{self, Escaping};

const READ_HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// Go `net.Listen("tcp", bind)`: an empty host means all addresses.
pub(crate) fn listen(bind: &str) -> io::Result<TcpListener> {
    let bind_first = |mut addrs: Vec<SocketAddr>| {
        // Go prefers IPv4 when a name has both.
        addrs.sort_by_key(SocketAddr::is_ipv6);
        std::net::TcpListener::bind(&addrs[..])
    };

    let listener = match bind.strip_prefix(':') {
        Some(port) => bind_first(format!("[::]:{port}").to_socket_addrs()?.collect())
            .or_else(|_| std::net::TcpListener::bind(format!("0.0.0.0:{port}"))),
        None => bind_first(bind.to_socket_addrs()?.collect()),
    }?;

    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// Serves until accepting connections fails for good.
pub(crate) async fn serve(listener: TcpListener, metrics: Arc<Metrics>) -> io::Error {
    let mut http = http1::Builder::new();
    http.title_case_headers(true)
        .timer(TokioTimer::new())
        .header_read_timeout(READ_HEADER_TIMEOUT);

    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(err) if err.kind() == io::ErrorKind::ConnectionAborted => continue,
            // Out of file descriptors: Go retries, too.
            Err(err) if matches!(err.raw_os_error(), Some(23 | 24)) => {
                tracing::error!("http: Accept error: {err}; retrying in 1s");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            Err(err) => return err,
        };

        let metrics = Arc::clone(&metrics);
        let service = service_fn(move |req: Request<hyper::body::Incoming>| {
            let metrics = Arc::clone(&metrics);
            // Reading `/proc` can block.
            spawn_blocking(move || handle(&metrics, req.uri().query().unwrap_or(""), req.headers()))
        });
        let conn = http.serve_connection(TokioIo::new(stream), service);

        tokio::spawn(async move {
            // An error means that the scraper is gone.
            let _ = conn.await;
        });
    }
}

/// Answers on every path, as in Go.
fn handle(metrics: &Metrics, query: &str, headers: &HeaderMap) -> Response<Full<Bytes>> {
    metrics.scrapes_in_flight.add(1);

    let header = |name: HeaderName| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };

    let filter: HashSet<String> = url::form_urlencoded::parse(query.as_bytes())
        .filter(|(key, _)| key == "name[]")
        .map(|(_, value)| value.into_owned())
        .collect();
    let mut families = metrics.gather();
    if !filter.is_empty() {
        families.retain(|family| filter.contains(&family.name));
    }

    let escaping = negotiate_escaping(header(ACCEPT));
    let mut body = text::encode(&families, escaping).into_bytes();

    let mut res = Response::builder()
        .header(
            CONTENT_TYPE,
            format!(
                "text/plain; version=0.0.4; charset=utf-8; escaping={}",
                escaping.name()
            ),
        )
        .header(VARY, "Accept")
        .header(VARY, "Accept-Encoding");

    // Go joins the values of the header.
    let accept_encoding: Vec<&str> = headers
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    if accepts_gzip(&accept_encoding.join(","))
        && let Ok(compressed) = gzip(&body)
    {
        body = compressed;
        res = res.header(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }

    metrics.scrapes_total.add("200", 1);
    metrics.scrapes_in_flight.add(-1);

    res.body(Full::from(body)).unwrap_or_default()
}

fn gzip(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

struct Clause<'a> {
    media_type: (&'a str, &'a str),
    q: f32,
    version: &'a str,
    escaping: &'a str,
}

/// Go `goautoneg.acceptSlice.Less`, which is not an order: a more specific type
/// also goes before one with a higher quality, depending on the neighbours.
fn goes_before(a: &Clause, b: &Clause) -> bool {
    a.q > b.q
        || (a.media_type.0 != "*" && b.media_type.0 == "*")
        || (a.media_type.1 != "*" && b.media_type.1 == "*")
}

/// The part of Go `expfmt.NegotiateAccept` that is left when the text format is
/// the only one: the escaping of the clauses up to the one that matches.
fn negotiate_escaping(accept: &str) -> Escaping {
    let mut clauses: Vec<Clause> = accept
        .split(',')
        .filter_map(|part| {
            let mut params = part.split(';');
            let media_type = params.next()?.trim();
            let media_type = match media_type.split_once('/') {
                Some((t, subtype)) => (t.trim(), subtype.trim()),
                None if media_type == "*" => ("*", "*"),
                None => return None,
            };

            let mut clause = Clause {
                media_type,
                q: 1.0,
                version: "",
                escaping: "",
            };
            for (key, value) in params.filter_map(|param| param.split_once('=')) {
                match key.trim() {
                    "q" => clause.q = value.trim().parse().unwrap_or(0.0),
                    "version" => clause.version = value.trim(),
                    "escaping" => clause.escaping = value.trim(),
                    _ => {}
                }
            }
            Some(clause)
        })
        .collect();
    // What Go `sort.Sort` does for up to 12 items.
    for i in 1..clauses.len() {
        for j in (1..=i).rev() {
            if !goes_before(&clauses[j], &clauses[j - 1]) {
                break;
            }
            clauses.swap(j, j - 1);
        }
    }

    let mut escaping = Escaping::default();
    for clause in clauses {
        if let Some(e) = Escaping::parse(clause.escaping) {
            escaping = e;
        }

        let is_text = match clause.media_type {
            ("text", "plain") => clause.version.is_empty() || clause.version == "0.0.4",
            ("text" | "*", "plain" | "*") => clause.version == "0.0.4",
            _ => false,
        };
        if is_text {
            break;
        }
    }
    escaping
}

/// Go offers `identity` before `gzip`, so `gzip` needs the higher quality.
fn accepts_gzip(accept_encoding: &str) -> bool {
    let quality = |offer: &str| {
        accept_encoding
            .split(',')
            .filter_map(|spec| {
                let mut params = spec.split(';');
                let name = params.next()?.trim();
                let q = params
                    .find_map(|p| p.trim().strip_prefix("q="))
                    .map_or(1.0, |q| q.trim().parse().unwrap_or(0.0));
                (name == offer || name == "*").then_some(q)
            })
            .fold(-1.0_f32, f32::max)
    };

    let gzip = quality("gzip");
    gzip > 0.0 && gzip > quality("identity")
}
