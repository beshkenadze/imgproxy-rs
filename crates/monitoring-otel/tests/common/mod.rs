//! An in-process OTLP collector that records what it gets over HTTP and gRPC.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use flate2::read::GzDecoder;
use http::{HeaderMap, HeaderValue, Request, Response};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// Everything here must finish long before that.
pub const LIMIT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
pub struct Recorded {
    pub path: String,
    pub headers: BTreeMap<String, String>,
    /// The protobuf message.
    pub body: Vec<u8>,
}

pub struct Collector {
    pub addr: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Collector {
    pub async fn start() -> Self {
        Self::new(None).await
    }

    /// Only accepts clients with a certificate of the test CA.
    #[allow(dead_code, reason = "not every test binary uses it")]
    pub async fn start_tls() -> Self {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut roots = RootCertStore::empty();
        let certs = |name: &str| CertificateDer::from_pem_file(tls_file(name)).unwrap();
        roots.add(certs("ca.pem")).unwrap();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
                .build()
                .unwrap();
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![certs("server.pem")],
                PrivateKeyDer::from_pem_file(tls_file("server.key")).unwrap(),
            )
            .unwrap();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Self::new(Some(TlsAcceptor::from(Arc::new(config)))).await
    }

    /// A collector that does not need the runtime of the test.
    #[allow(dead_code, reason = "not every test binary uses it")]
    pub fn start_on_thread() -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                sender.send(Self::start().await).unwrap();
                std::future::pending::<()>().await;
            });
        });
        receiver.recv_timeout(LIMIT).unwrap()
    }

    async fn new(tls: Option<TlsAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let requests = Arc::new(Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let recorded = Arc::clone(&recorded);
                let tls = tls.clone();
                tokio::spawn(async move {
                    match tls {
                        None => {
                            let mut preface = [0; 3];
                            while stream.peek(&mut preface).await.unwrap_or(3) < 3 {}
                            serve(stream, preface == *b"PRI", recorded).await;
                        }
                        Some(tls) => {
                            if let Ok(stream) = tls.accept(stream).await {
                                let is_h2 = stream.get_ref().1.alpn_protocol() == Some(b"h2");
                                serve(stream, is_h2, recorded).await;
                            }
                        }
                    }
                });
            }
        });

        Self { addr, requests }
    }

    /// Everything that came to `path`.
    pub fn requests(&self, path: &str) -> Vec<Recorded> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|r| r.path == path)
            .cloned()
            .collect()
    }
}

/// Over HTTP/2, a client that is not gRPC speaks OTLP/HTTP.
async fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    is_h2: bool,
    recorded: Arc<Mutex<Vec<Recorded>>>,
) {
    let service = service_fn(move |req: Request<Incoming>| {
        let is_grpc = req
            .headers()
            .get("content-type")
            .is_some_and(|v| v == "application/grpc");
        handle(req, is_grpc, Arc::clone(&recorded))
    });
    let io = TokioIo::new(stream);
    if is_h2 {
        let http = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
        let _ = http.serve_connection(io, service).await;
    } else {
        let http = hyper::server::conn::http1::Builder::new();
        let _ = http.serve_connection(io, service).await;
    }
}

pub fn tls_file(name: &str) -> String {
    format!("{}/testdata/tls/{name}", env!("CARGO_MANIFEST_DIR"))
}

async fn handle(
    req: Request<Incoming>,
    is_grpc: bool,
    recorded: Arc<Mutex<Vec<Recorded>>>,
) -> Result<Response<http_body_util::combinators::BoxBody<Bytes, Infallible>>, Infallible> {
    let path = req.uri().path().to_owned();
    let headers: BTreeMap<_, _> = req
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_owned()))
        .collect();
    let mut body = req.into_body().collect().await.unwrap().to_bytes();

    let mut is_gzip = headers.get("content-encoding").is_some_and(|v| v == "gzip");
    if is_grpc {
        // The compression flag and the length.
        is_gzip = body[0] == 1;
        body = body.slice(5..);
    }
    let body = if is_gzip {
        let mut data = Vec::new();
        GzDecoder::new(&body[..]).read_to_end(&mut data).unwrap();
        data
    } else {
        body.to_vec()
    };
    recorded.lock().unwrap().push(Recorded {
        path,
        headers,
        body,
    });

    let res = if is_grpc {
        let mut trailers = HeaderMap::new();
        trailers.insert("grpc-status", HeaderValue::from_static("0"));
        Response::builder()
            .header("content-type", "application/grpc")
            .body(
                Full::new(Bytes::from_static(&[0; 5]))
                    .with_trailers(async { Some(Ok(trailers)) })
                    .boxed(),
            )
    } else {
        Response::builder()
            .header("content-type", "application/x-protobuf")
            .body(Full::new(Bytes::new()).boxed())
    };
    Ok(res.unwrap())
}
