//! Port of the Go `fetcher/transport/generichttp` package: the transport of
//! `http://` and `https://` URLs.

mod body;
mod config;
mod errors;
mod proxy;
mod resolver;
mod storage_client;

use std::error::Error as StdError;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::TryStreamExt;
use http::header::{CONNECTION, CONTENT_LENGTH, HOST, HeaderValue, TRANSFER_ENCODING};
use http::{Method, Response};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_privatenet as privatenet;
use imgproxy_storage::{Body, Context};
use tokio_util::io::StreamReader;
use tower::util::MapResponseLayer;

use crate::{Request, RoundTripper, Url, error_chain};
use errors::{TransportError, new_source_address_error};
use proxy::Proxies;
use resolver::{RejectedAddress, VerifyingResolver};

pub(crate) use body::HttpBody;
pub(crate) use storage_client::storage_client;

pub use config::Config;
pub use errors::SourceAddressError;
pub use proxy::ProxyConfig;

/// The dial timeout plus the TLS handshake timeout of the Go transport: here
/// one timeout covers both.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30 + 10);
const TCP_KEEP_ALIVE: Duration = Duration::from_secs(30);
const MAX_IDLE_CONNS_PER_HOST: usize = 100;
/// Go limits the size of the response headers, not their number; the default
/// limit of hyper is 100.
const MAX_RESPONSE_HEADERS: usize = 1000;

tokio::task_local! {
    /// Whether the current request opened its connection. The client connects
    /// inside the future of the request; it moves a connection attempt to
    /// another task only when the request got a pooled connection instead.
    static HAS_CONNECTED: AtomicBool;
}

/// Go `http.Transport` as `generichttp.New` configures it. It does not follow
/// redirects: the client in `imgproxy-fetcher` sends every hop through it, so
/// every hop gets its address verified.
pub struct HttpTransport {
    direct_client: reqwest::Client,
    /// Always uses the proxy. The choice is not left to the client, because it
    /// normalizes the port of the URL, and it does not keep the direct and the
    /// proxied connections to one address apart.
    proxied_client: reqwest::Client,
    proxies: Arc<Proxies>,
    config: Arc<Config>,
    verify_networks: bool,
}

impl HttpTransport {
    pub fn new(verify_networks: bool, config: &Config) -> Result<Self> {
        config.validate()?;

        let config = Arc::new(config.clone());
        let proxies = Arc::new(Proxies::new(&config.proxy));

        let configured = proxies.clone();
        // A custom proxy also keeps the client from reading the environment.
        let proxy = reqwest::Proxy::custom(move |url| {
            configured
                .for_scheme(url.scheme())
                .and_then(|proxy| proxy.as_ref().ok())
                .cloned()
        });

        Ok(Self {
            direct_client: build_client(verify_networks, &config, |b| b.no_proxy())?,
            proxied_client: build_client(verify_networks, &config, |b| b.proxy(proxy))?,
            proxies,
            config,
            verify_networks,
        })
    }

    /// Checks a host that is an IP address, because the client connects to it
    /// without the resolver. `url` is the URL that the client gets: its host is
    /// normalized, so `http://2130706433/` is seen as `127.0.0.1` here.
    fn verify_ip_literal(&self, url: &reqwest::Url) -> Result<()> {
        let ip = match url.host() {
            Some(url::Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
            Some(url::Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
            // The parser recognizes IPv4 only in URLs of the web schemes, the
            // URL of a SOCKS proxy is not one of them.
            Some(url::Host::Domain(host)) => host.parse().ok(),
            None => None,
        };

        match ip {
            Some(ip) if self.verify_networks => verify_ip(ip, dial_port(url), &self.config),
            _ => Ok(()),
        }
    }

    async fn send(
        &self,
        url: &reqwest::Url,
        proxy: Option<&reqwest::Url>,
        req: &Request,
    ) -> Result<reqwest::Response> {
        let client = match proxy {
            Some(_) => &self.proxied_client,
            None => &self.direct_client,
        };

        let build = || {
            let mut headers = req.headers.clone();

            // Go sends the host as it is in the URL, the client would drop a
            // default port.
            if !headers.contains_key(HOST)
                && req.url.host().is_ascii()
                && !req.url.host().contains('%')
                && let Ok(host) = HeaderValue::from_str(req.url.host())
            {
                headers.insert(HOST, host);
            }
            if !is_keep_alive(&self.config) {
                headers.insert(CONNECTION, HeaderValue::from_static("close"));
            }

            let mut out = reqwest::Request::new(Method::GET, url.clone());
            *out.headers_mut() = headers;
            out
        };

        // The server can close an idle connection at the moment when it is used
        // again. Go sends a GET again if it failed on a reused connection, the
        // client does it only if it did not write the request.
        loop {
            let attempt = async {
                let res = client.execute(build()).await;
                (res, HAS_CONNECTED.with(|c| c.load(Ordering::Relaxed)))
            };
            let (res, has_connected) = HAS_CONNECTED.scope(AtomicBool::new(false), attempt).await;

            match res {
                Err(err) if !has_connected && is_connection_lost(&err) => {}
                res => return res.map_err(|err| self.wrap_send_error(err, proxy.unwrap_or(url))),
            }
        }
    }

    /// `dialed` is the URL of the proxy or of the source.
    fn wrap_send_error(&self, err: reqwest::Error, dialed: &reqwest::Url) -> Error {
        if let Some(RejectedAddress(ip)) = error_chain(&err).find_map(|err| err.downcast_ref()) {
            // Repeat the check, now with the port, which the resolver does not know.
            if let Err(err) = verify_ip(*ip, dial_port(dialed), &self.config) {
                return err;
            }
        }

        if err.is_timeout() {
            return Error::new(io::Error::new(ErrorKind::TimedOut, TransportError(err)));
        }

        Error::new(TransportError(err))
    }
}

#[async_trait]
impl RoundTripper for HttpTransport {
    async fn round_trip(&self, req: &Request) -> Result<Response<Body>> {
        let url = client_url(&req.url)?;

        // As in Go, only the address that is dialed gets checked: with a proxy
        // it is the address of the proxy.
        let proxy = self.proxies.for_url(&url, req.url.port())?;
        self.verify_ip_literal(proxy.unwrap_or(&url))?;

        let res = req.ctx.run(self.send(&url, proxy, req)).await??;

        Ok(convert_response(res, &req.ctx))
    }
}

fn is_keep_alive(config: &Config) -> bool {
    config.client_keep_alive_timeout.is_positive()
}

fn note_connection<C>(conn: C) -> C {
    // Fails outside of a request, see `HAS_CONNECTED`.
    let _ = HAS_CONNECTED.try_with(|c| c.store(true, Ordering::Relaxed));
    conn
}

fn build_client(
    verify_networks: bool,
    config: &Arc<Config>,
    set_proxy: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        // The Go transport does not enable HTTP/2, because it has a custom dialer.
        .http1_only()
        .http1_title_case_headers()
        .http1_allow_obsolete_multiline_headers_in_responses(true)
        .http1_max_headers(MAX_RESPONSE_HEADERS)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .referer(false)
        // Another crate can turn these features of reqwest on.
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(TCP_KEEP_ALIVE)
        .tcp_keepalive_interval(TCP_KEEP_ALIVE)
        .pool_idle_timeout(config.client_keep_alive_timeout.unsigned_abs())
        .pool_max_idle_per_host(if is_keep_alive(config) {
            MAX_IDLE_CONNS_PER_HOST
        } else {
            0
        })
        .tls_danger_accept_invalid_certs(config.ignore_ssl_verification)
        .connector_layer(MapResponseLayer::new(note_connection));

    if verify_networks {
        builder = builder.dns_resolver(VerifyingResolver::new(config.clone()));
    }

    set_proxy(builder)
        .build()
        .map_err(|err| Error::new(TransportError(err)))
}

/// Converts the URL for the client. The client resolves dot segments in the
/// path, which Go sends as they are.
fn client_url(url: &Url) -> Result<reqwest::Url> {
    if url.hostname().is_empty() {
        return Err(Error::text("http: no Host in request URL"));
    }

    let mut raw = format!("{}://{}{}", url.scheme(), url.host(), url.escaped_path());
    if !url.raw_query().is_empty() {
        raw.push('?');
        raw.push_str(url.raw_query());
    }

    reqwest::Url::parse(&raw).map_err(Error::new)
}

fn dial_port(url: &reqwest::Url) -> u16 {
    url.port_or_known_default().unwrap_or(1080)
}

/// Reports whether the server closed the connection without a response.
fn is_connection_lost(err: &reqwest::Error) -> bool {
    !err.is_connect()
        && error_chain(err).any(|err| {
            err.downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_incomplete_message)
                || err.downcast_ref::<io::Error>().is_some_and(|err| {
                    matches!(
                        err.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                    )
                })
        })
}

fn convert_response(mut res: reqwest::Response, ctx: &Context) -> Response<Body> {
    let mut out = Response::new(());
    *out.status_mut() = res.status();
    *out.version_mut() = res.version();
    *out.headers_mut() = std::mem::take(res.headers_mut());

    let headers = out.headers_mut();
    let is_chunked = headers.contains_key(TRANSFER_ENCODING);
    let ends_with_connection = !is_chunked && !headers.contains_key(CONTENT_LENGTH);

    // Go removes these headers from a chunked response.
    if is_chunked {
        headers.remove(TRANSFER_ENCODING);
        headers.remove(CONTENT_LENGTH);
    }

    let stream = res
        .bytes_stream()
        .map_err(|err| io::Error::other(TransportError(err)));
    let body = HttpBody::new(StreamReader::new(stream), ctx, ends_with_connection);

    out.map(|()| Box::new(body) as Body)
}

/// Checks an address in the form `ip` or `ip:port`.
pub fn verify_source_network(addr: &str, config: &Config) -> Result<()> {
    let ip = match addr.parse::<SocketAddr>() {
        Ok(addr) => Some(addr.ip()),
        Err(_) => addr.parse().ok(),
    };

    match ip {
        Some(ip) => check_ip(ip, addr, config),
        None => Err(new_source_address_error(format!(
            "Invalid source address: {addr}"
        ))),
    }
}

fn verify_ip(ip: IpAddr, port: u16, config: &Config) -> Result<()> {
    check_ip(ip, &SocketAddr::new(ip, port).to_string(), config)
}

fn check_ip(ip: IpAddr, addr: &str, config: &Config) -> Result<()> {
    let kind = if !config.allow_loopback_source_addresses && privatenet::is_loopback(ip) {
        "Loopback"
    } else if !config.allow_link_local_source_addresses && privatenet::is_link_local(ip) {
        "Link-local"
    } else if !config.allow_private_source_addresses && privatenet::is_private(ip) {
        "Private"
    } else {
        return Ok(());
    };

    Err(new_source_address_error(format!(
        "{kind} source address is not allowed: {addr}"
    )))
}

/// The error and its sources in one line: the message of a `reqwest::Error`
/// does not include them.
fn join_chain(err: &(dyn StdError + 'static)) -> String {
    let mut messages: Vec<String> = error_chain(err).map(ToString::to_string).collect();
    messages.dedup();
    messages.join(": ")
}

#[cfg(test)]
mod tests;
