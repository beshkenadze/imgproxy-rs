//! OTLP exporters over HTTP and gRPC, and the Go `builders.go`.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use http::header::{CONTENT_ENCODING, CONTENT_TYPE, USER_AGENT};
use http::{HeaderMap, HeaderName, HeaderValue, Request, Response, Uri};
use hyper_util::rt::TokioIo;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use opentelemetry_http::{HttpClient, HttpError};
use opentelemetry_otlp::{
    Compression, ExporterBuildError, LogExporter, MetricExporter, RetryPolicy, SpanExporter,
    WithExportConfig, WithHttpConfig, WithTonicConfig,
};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::LogBatch;
use opentelemetry_sdk::metrics::Temporality;
use opentelemetry_sdk::metrics::data::ResourceMetrics;
use opentelemetry_sdk::metrics::exporter::PushMetricExporter;
use opentelemetry_sdk::trace::SpanData;
use tokio::net::UnixStream;
use tokio::runtime::Handle;
use tonic::metadata::{MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint};
use tower::service_fn;

use crate::config::{Config, Protocol};
use crate::runtime::Exports;
use crate::settings::{Identity, Settings, Signal, Tls, has_certs};
use crate::url::path_unescape;
use crate::warn;

/// The builders of the three signals have the same methods, but no common type.
macro_rules! build {
    ($builder:expr, $signal:expr, $protocol:expr, $tls:expr, $exports:expr, $env:expr) => {{
        let exports: &Exports = $exports;
        let signal = $signal;
        let settings = Settings::new(signal, $protocol, $tls, $env);
        let connect_error = |err: String| {
            Error::text(err).with_prefix(format!(
                "can't connect to OpenTelemetry collector for {}",
                signal.name()
            ))
        };
        let built: std::result::Result<_, ExporterBuildError> = match $protocol {
            Protocol::Grpc => {
                let mut builder = $builder
                    .with_tonic()
                    .with_channel(grpc_channel(&settings, exports).map_err(connect_error)?)
                    .with_interceptor(grpc_headers(&settings).map_err(connect_error)?)
                    .with_timeout(settings.timeout)
                    .with_retry_policy(retry_policy());
                if settings.gzip {
                    builder = builder.with_compression(Compression::Gzip);
                }
                builder.build()
            }
            Protocol::HttpProtobuf => {
                // The error of the exporter has the whole URL, which can hold a
                // secret.
                if settings.endpoint.parse::<Uri>().is_err() {
                    return Err(connect_error("invalid URL".to_owned()));
                }
                let mut builder = $builder
                    .with_http()
                    .with_protocol(opentelemetry_otlp::Protocol::HttpBinary)
                    .with_http_client(Http::new(&settings, exports).map_err(connect_error)?)
                    .with_endpoint(settings.endpoint.as_str())
                    .with_timeout(settings.timeout)
                    .with_retry_policy(retry_policy());
                if settings.gzip {
                    builder = builder.with_compression(Compression::Gzip);
                }
                builder.build()
            }
        };
        built
            .map(|inner| Exporter {
                inner,
                timeout: settings.timeout,
                exports: exports.clone(),
                caller: Handle::current(),
            })
            .map_err(|err| connect_error(err.to_string()))
    }};
}

pub(crate) struct Exporters {
    pub traces: Exporter<SpanExporter>,
    pub metrics: Option<Exporter<MetricExporter>>,
    pub logs: Option<Exporter<LogExporter>>,
}

impl Exporters {
    pub fn new(
        config: &Config,
        temporality: Temporality,
        exports: &Exports,
        env: &Env,
    ) -> Result<Self> {
        let tls = tls_config(config)?;
        let protocol =
            |specific: Option<Protocol>| specific.or(config.protocol).unwrap_or(Protocol::Grpc);

        Ok(Self {
            traces: build!(
                SpanExporter::builder(),
                Signal::Traces,
                protocol(config.traces_protocol),
                tls.clone(),
                exports,
                env
            )?,
            metrics: config
                .enable_metrics
                .then(|| {
                    build!(
                        MetricExporter::builder().with_temporality(temporality),
                        Signal::Metrics,
                        protocol(config.metrics_protocol),
                        tls.clone(),
                        exports,
                        env
                    )
                })
                .transpose()?,
            logs: config
                .enable_logs
                .then(|| {
                    build!(
                        LogExporter::builder(),
                        Signal::Logs,
                        protocol(config.logs_protocol),
                        tls,
                        exports,
                        env
                    )
                })
                .transpose()?,
        })
    }
}

/// Go `buildTLSConfig`. Without a server certificate, the client certificate
/// is not used either.
fn tls_config(config: &Config) -> Result<Option<Tls>> {
    if config.server_cert.is_empty() {
        return Ok(None);
    }
    if !has_certs(&config.server_cert) {
        return Err(Error::text("can't load OpenTelemetry server cert"));
    }

    let identity = if config.client_cert.is_empty() || config.client_key.is_empty() {
        None
    } else {
        let identity = Identity::new(config.client_cert.clone(), config.client_key.clone())
            .map_err(|err| {
                Error::text(err).with_prefix("can't load OpenTelemetry client cert/key pair")
            })?;
        Some(identity)
    };

    Ok(Some(Tls {
        roots: Some(config.server_cert.clone()),
        identity,
    }))
}

/// The policy of the Go exporters. The timeout of the export covers the
/// retries, too, so with the default one there is a single retry.
fn retry_policy() -> RetryPolicy {
    RetryPolicy::disabled()
        .with_max_retries(8)
        .with_initial_delay(Duration::from_secs(5))
        .with_max_delay(Duration::from_secs(30))
        .with_max_jitter(Duration::from_secs(1))
}

fn grpc_channel(settings: &Settings, exports: &Exports) -> std::result::Result<Channel, String> {
    let to_string = |err: tonic::transport::Error| err.to_string();

    // tonic has no TLS for its own Unix sockets. In Go, certificates win over
    // the insecure scheme, and the name of the server is `localhost`.
    let tls_socket = settings
        .endpoint
        .strip_prefix("unix:")
        .filter(|_| settings.tls.is_some())
        .map(socket_path);
    let uri = match tls_socket {
        Some(_) => "https://localhost".to_owned(),
        None => settings.endpoint.clone(),
    };

    let is_https = uri.starts_with("https:");
    let mut endpoint = Endpoint::from_shared(uri).map_err(to_string)?;
    if is_https {
        let mut tls = ClientTlsConfig::new();
        match settings.tls.as_ref().and_then(|tls| tls.roots.as_ref()) {
            Some(roots) => tls = tls.ca_certificate(Certificate::from_pem(roots)),
            None => tls = tls.with_native_roots(),
        }
        if let Some(id) = settings.tls.as_ref().and_then(|tls| tls.identity.as_ref()) {
            tls = tls.identity(tonic::transport::Identity::from_pem(&id.cert, &id.key));
        }
        endpoint = endpoint.tls_config(tls).map_err(to_string)?;
    }

    let _runtime = exports.runtime().enter();
    Ok(match tls_socket {
        Some(path) => endpoint.connect_with_connector_lazy(service_fn(move |_: Uri| {
            let stream = UnixStream::connect(path.clone());
            async { stream.await.map(TokioIo::new) }
        })),
        None => endpoint.connect_lazy(),
    })
}

/// The path of a Unix socket from the part of its URL after the scheme. Go
/// decodes it, unless it is relative.
fn socket_path(url: &str) -> PathBuf {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let path = path.strip_prefix("//").unwrap_or(path);
    let decoded = path.starts_with('/').then(|| path_unescape(path)).flatten();
    OsString::from_vec(decoded.unwrap_or_else(|| path.into())).into()
}

/// Replaces the headers that the exporter took from the environment of the
/// process.
fn grpc_headers(
    settings: &Settings,
) -> std::result::Result<
    impl FnMut(tonic::Request<()>) -> tonic::Result<tonic::Request<()>> + Clone + use<>,
    String,
> {
    let mut headers = MetadataMap::new();
    for (key, value) in &settings.headers {
        let key = key.to_lowercase();
        if key.ends_with("-bin") {
            let key = MetadataKey::from_bytes(key.as_bytes()).map_err(|err| err.to_string())?;
            headers.insert_bin(key, MetadataValue::from_bytes(value));
        } else {
            let key = MetadataKey::from_bytes(key.as_bytes()).map_err(|err| err.to_string())?;
            // Go starts, but its client refuses every call with such a value.
            let value = std::str::from_utf8(value).map_err(|err| err.to_string())?;
            let value = MetadataValue::try_from(value).map_err(|err| err.to_string())?;
            headers.insert(key, value);
        }
    }

    Ok(move |mut req: tonic::Request<()>| {
        let user_agent = req.metadata().get("user-agent").cloned();
        *req.metadata_mut() = headers.clone();
        if let Some(user_agent) = user_agent {
            req.metadata_mut().insert("user-agent", user_agent);
        }
        Ok(req)
    })
}

/// The HTTP client of an exporter.
#[derive(Debug)]
struct Http {
    client: reqwest::Client,
    headers: HeaderMap,
    exports: Exports,
}

impl Http {
    fn new(settings: &Settings, exports: &Exports) -> std::result::Result<Self, String> {
        let to_string = |err: reqwest::Error| err.to_string();

        let mut client = reqwest::Client::builder()
            .timeout(settings.timeout)
            .no_proxy();
        if let Some(proxy) = &settings.proxy {
            let exceptions = reqwest::NoProxy::from_string(&proxy.exceptions);
            let proxy = reqwest::Proxy::all(&proxy.url).map_err(to_string)?;
            client = client.proxy(proxy.no_proxy(exceptions));
        }
        if let Some(tls) = &settings.tls {
            if let Some(roots) = &tls.roots {
                let roots = reqwest::Certificate::from_pem_bundle(roots.as_bytes());
                client = client.tls_certs_only(roots.map_err(to_string)?);
            }
            if let Some(id) = &tls.identity {
                let pem = format!("{}\n{}", id.cert, id.key);
                let id = reqwest::Identity::from_pem(pem.as_bytes()).map_err(to_string)?;
                client = client.identity(id);
            }
        }

        let mut headers = HeaderMap::new();
        for (key, value) in &settings.headers {
            headers.insert(
                HeaderName::from_bytes(key.as_bytes()).map_err(|err| err.to_string())?,
                HeaderValue::from_bytes(value).map_err(|err| err.to_string())?,
            );
        }

        Ok(Self {
            client: client.build().map_err(to_string)?,
            headers,
            exports: exports.clone(),
        })
    }
}

#[async_trait::async_trait]
impl HttpClient for Http {
    async fn send_bytes(
        &self,
        request: Request<Bytes>,
    ) -> std::result::Result<Response<Bytes>, HttpError> {
        let (parts, body) = request.into_parts();

        // The others come from the environment of the process. As in Go, the ones
        // of the user replace the agent, but do not lie about the body.
        let mut headers = HeaderMap::new();
        if let Some(agent) = parts.headers.get(USER_AGENT) {
            headers.insert(USER_AGENT, agent.clone());
        }
        headers.extend(self.headers.clone());
        for name in [CONTENT_TYPE, CONTENT_ENCODING] {
            if let Some(value) = parts.headers.get(&name) {
                headers.insert(name, value.clone());
            }
        }

        let request = self
            .client
            .request(parts.method, parts.uri.to_string())
            .headers(headers)
            .body(body);

        self.exports
            .runtime()
            .spawn(async move {
                let mut response = request.send().await?;
                let mut result = Response::new(Bytes::new());
                *result.status_mut() = response.status();
                *result.headers_mut() = std::mem::take(response.headers_mut());
                *result.body_mut() = response.bytes().await?;
                Ok(result)
            })
            .await?
            // The URL can hold a secret.
            .map_err(|err: reqwest::Error| err.without_url().into())
    }
}

/// Logs the errors of an exporter, like the Go error handler.
#[derive(Debug)]
pub(crate) struct Exporter<E> {
    inner: E,
    timeout: Duration,
    exports: Exports,
    caller: Handle,
}

impl<E> Exporter<E> {
    async fn run(
        &self,
        error_prefix: &str,
        export: impl Future<Output = OTelSdkResult>,
    ) -> OTelSdkResult {
        let res = self.exports.run(self.timeout, export).await;
        if let Err(err) = &res {
            // The logger can be locked by a line that waits for this very
            // export, so neither this thread nor the one of the exports logs.
            let message = format!("{error_prefix}{err}");
            self.caller.spawn(async move { warn(message) });
        }
        res
    }
}

impl opentelemetry_sdk::trace::SpanExporter for Exporter<SpanExporter> {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        self.run("traces export: ", self.inner.export(batch)).await
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

impl opentelemetry_sdk::logs::LogExporter for Exporter<LogExporter> {
    async fn export(&self, batch: LogBatch<'_>) -> OTelSdkResult {
        self.run("", self.inner.export(batch)).await
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

impl PushMetricExporter for Exporter<MetricExporter> {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        self.run("failed to upload metrics: ", self.inner.export(metrics))
            .await
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn temporality(&self) -> Temporality {
        self.inner.temporality()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_paths() {
        for (url, want) in [
            ("///tmp/otel%20collector.sock", "/tmp/otel collector.sock"),
            ("///tmp/s?query#fragment", "/tmp/s"),
            ("/tmp/%D0%B0#a?b", "/tmp/а"),
            ("relative%20path?query", "relative%20path"),
        ] {
            assert_eq!(socket_path(url), PathBuf::from(want), "{url}");
        }
    }
}
