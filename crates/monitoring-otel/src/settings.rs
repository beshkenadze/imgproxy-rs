//! What the Go OTLP exporters read from the environment.
//!
//! The Rust exporters have other rules and defaults, and read the environment
//! of the process, so everything is resolved here and passed to them.
//!
//! The Go exporters of traces and metrics share one set of rules, the exporter
//! of logs has another one: it takes the variable of the signal or, if that is
//! not set or not valid, the common one, while the others apply both in turn.

use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

use imgproxy_env::Env;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign::CertifiedKey;

use crate::config::Protocol;
use crate::url::{Url, path_unescape};
use crate::warn;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Stands for Go's "no timeout".
const NO_TIMEOUT: Duration = Duration::from_secs(365 * 24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Traces,
    Metrics,
    Logs,
}

impl Signal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Traces => "traces",
            Self::Metrics => "metrics",
            Self::Logs => "logs",
        }
    }
}

/// PEM data.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tls {
    pub roots: Option<String>,
    pub identity: Option<Identity>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Identity {
    pub cert: String,
    pub key: String,
}

impl Identity {
    /// Go `tls.X509KeyPair`: checks that the key belongs to the certificate.
    pub fn new(cert: String, key: String) -> Result<Self, String> {
        let certs = CertificateDer::pem_slice_iter(cert.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?;
        if certs.is_empty() {
            return Err("tls: failed to find any PEM data in certificate input".to_owned());
        }
        let der = PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(|err| err.to_string())?;
        CertifiedKey::from_der(certs, der, &rustls::crypto::aws_lc_rs::default_provider())
            .map_err(|err| err.to_string())?;

        Ok(Self { cert, key })
    }
}

/// Go `CertPool.AppendCertsFromPEM`: whether there is at least one certificate.
pub(crate) fn has_certs(pem: &str) -> bool {
    CertificateDer::pem_slice_iter(pem.as_bytes()).any(|cert| cert.is_ok())
}

/// The settings of the exporter of one signal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    /// With a scheme. For gRPC, without a path.
    pub endpoint: String,
    /// The values do not have to be UTF-8.
    pub headers: BTreeMap<String, Vec<u8>>,
    pub gzip: bool,
    pub timeout: Duration,
    pub tls: Option<Tls>,
    /// Only HTTP uses it.
    pub proxy: Option<Proxy>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Proxy {
    pub url: String,
    pub exceptions: String,
}

impl Proxy {
    /// Go `http.ProxyFromEnvironment`, which does not use a proxy for the local
    /// host.
    fn new(endpoint: &str, env: &Env) -> Option<Self> {
        let endpoint = ::url::Url::parse(endpoint).ok()?;
        let is_local = match endpoint.host()? {
            ::url::Host::Domain(name) => name == "localhost",
            ::url::Host::Ipv4(ip) => ip.is_loopback(),
            ::url::Host::Ipv6(ip) => ip.is_loopback(),
        };
        if is_local {
            return None;
        }

        let get = |name: &str| {
            [name.to_uppercase(), name.to_lowercase()]
                .iter()
                .find_map(|name| env.get(name).filter(|value| !value.is_empty()))
                .map(str::to_owned)
        };
        Some(Self {
            url: get(&format!("{}_proxy", endpoint.scheme()))?,
            exceptions: get("no_proxy").unwrap_or_default(),
        })
    }
}

impl Settings {
    /// `tls` comes from the imgproxy variables and replaces the certificates of
    /// the OpenTelemetry ones.
    pub fn new(signal: Signal, protocol: Protocol, tls: Option<Tls>, env: &Env) -> Self {
        let vars = Vars { signal, env };
        let is_logs = signal == Signal::Logs;

        let tls = tls.or_else(|| if is_logs { vars.logs_tls() } else { vars.tls() });

        let endpoint = match protocol {
            Protocol::Grpc => vars.grpc_endpoint(tls.is_some()),
            Protocol::HttpProtobuf => vars.http_endpoint(),
        };

        let timeout = vars
            .resolve("TIMEOUT", parse_timeout)
            .unwrap_or(DEFAULT_TIMEOUT);

        Self {
            proxy: Proxy::new(&endpoint, env),
            endpoint,
            headers: vars.headers(),
            gzip: vars
                .resolve("COMPRESSION", |v| match v.to_lowercase().as_str() {
                    "gzip" => Ok(true),
                    "none" => Ok(false),
                    _ => Err("unknown compression"),
                })
                .unwrap_or(false),
            timeout: if timeout.is_zero() {
                NO_TIMEOUT
            } else {
                timeout
            },
            tls,
        }
    }
}

struct Vars<'a> {
    signal: Signal,
    env: &'a Env,
}

impl<'a> Vars<'a> {
    /// The value for the signal and the common one, without the empty ones.
    fn values(&self, key: &str) -> impl Iterator<Item = (String, &'a str)> {
        let signal = self.signal.name().to_uppercase();
        let is_logs = self.signal == Signal::Logs;
        [
            format!("OTEL_EXPORTER_OTLP_{signal}_{key}"),
            format!("OTEL_EXPORTER_OTLP_{key}"),
        ]
        .into_iter()
        .filter_map(move |name| {
            let value = self.env.get(&name)?;
            // The exporter of logs does not trim.
            let value = if is_logs { value } else { value.trim() };
            (!value.is_empty()).then_some((name, value))
        })
    }

    /// The first valid value. For traces and metrics, it is the last one that
    /// Go applies.
    fn resolve<T>(
        &self,
        key: &str,
        parse: impl Fn(&'a str) -> Result<T, &'static str>,
    ) -> Option<T> {
        self.values(key)
            .find_map(|(name, value)| match parse(value) {
                Ok(value) => Some(value),
                Err(err) => {
                    warn(format!("invalid value for {name}: {err}"));
                    None
                }
            })
    }

    fn url(&self) -> Option<(bool, Url<'a>)> {
        self.values("ENDPOINT").find_map(|(name, value)| {
            let url = Url::parse(value);
            if url.is_none() {
                warn(format!("invalid value for {name}: invalid URL"));
            }
            Some((name.ends_with("OTLP_ENDPOINT"), url?))
        })
    }

    fn insecure_var(&self) -> bool {
        // Traces and metrics take everything but "true" for false.
        let is_logs = self.signal == Signal::Logs;
        self.resolve("INSECURE", |v| match v.to_lowercase().as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ if is_logs => Err("invalid boolean"),
            _ => Ok(false),
        })
        .unwrap_or(false)
    }

    fn grpc_endpoint(&self, has_tls: bool) -> String {
        let url = self.url().map(|(_, url)| url);
        let insecure = url
            .as_ref()
            .and_then(Url::insecure)
            .unwrap_or_else(|| self.insecure_var());
        let target = url.as_ref().map_or("localhost:4317", Url::grpc_target);

        if target.starts_with("unix:") {
            return target.to_owned();
        }

        // The DNS server of `dns://server/host` is not supported.
        let address = ["dns:", "passthrough:"]
            .iter()
            .find_map(|scheme| target.strip_prefix(scheme))
            .map_or(target, |rest| match rest.strip_prefix("//") {
                Some(rest) => rest.split_once('/').map_or(rest, |(_, address)| address),
                None => rest,
            });

        // In Go, certificates win over an insecure scheme.
        let scheme = if insecure && !has_tls {
            "http"
        } else {
            "https"
        };
        let has_port = address
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()));
        let port = if has_port { "" } else { ":443" };
        format!("{scheme}://{address}{port}")
    }

    fn http_endpoint(&self) -> String {
        let default_path = format!("/v1/{}", self.signal.name());

        let Some((is_base, url)) = self.url() else {
            let scheme = if self.insecure_var() { "http" } else { "https" };
            return format!("{scheme}://localhost:4318{default_path}");
        };

        let path = match url.path {
            path if is_base => format!("{}{default_path}", path.strip_suffix('/').unwrap_or(path)),
            "" => "/".to_owned(),
            path => path.to_owned(),
        };

        let insecure = match url.insecure() {
            Some(insecure) => insecure,
            None if self.signal == Signal::Logs && !url.scheme.is_empty() => true,
            None => self.insecure_var(),
        };
        let scheme = if insecure { "http" } else { "https" };
        format!("{scheme}://{}{path}", url.host)
    }

    fn headers(&self) -> BTreeMap<String, Vec<u8>> {
        let is_logs = self.signal == Signal::Logs;

        for (name, value) in self.values("HEADERS") {
            let mut valid = true;
            let mut headers = BTreeMap::new();
            for header in value.split(',') {
                match parse_header(header) {
                    Ok((key, value)) => {
                        headers.insert(key.to_owned(), value);
                    }
                    Err(err) => {
                        valid = false;
                        warn(format!("invalid value for {name}: {err}"));
                    }
                }
            }
            if valid || !is_logs {
                return headers;
            }
        }
        BTreeMap::new()
    }

    /// Each valid value replaces the common one of the same kind.
    fn tls(&self) -> Option<Tls> {
        let roots = self
            .values("CERTIFICATE")
            .find_map(|(name, path)| or_warn(&name, load_roots(path)));
        let keys: Vec<_> = self.values("CLIENT_KEY").collect();
        let identity = self.values("CLIENT_CERTIFICATE").find_map(|(name, cert)| {
            let key_name = name.replace("CLIENT_CERTIFICATE", "CLIENT_KEY");
            let (_, key) = keys.iter().find(|(name, _)| *name == key_name)?;
            or_warn(&name, load_identity(cert, key))
        });

        (roots.is_some() || identity.is_some()).then_some(Tls { roots, identity })
    }

    /// Only the first value counts, and one error discards everything.
    fn logs_tls(&self) -> Option<Tls> {
        let roots = self
            .values("CERTIFICATE")
            .next()
            .map(|(_, path)| load_roots(path))
            .transpose();

        let keys: Vec<_> = self.values("CLIENT_KEY").collect();
        let identity = self
            .values("CLIENT_CERTIFICATE")
            .find_map(|(name, cert)| {
                let key_name = name.replace("CLIENT_CERTIFICATE", "CLIENT_KEY");
                let (_, key) = keys.iter().find(|(name, _)| *name == key_name)?;
                Some(load_identity(cert, key))
            })
            .transpose();

        match (roots, identity) {
            (Ok(None), Ok(None)) => None,
            (Ok(roots), Ok(identity)) => Some(Tls { roots, identity }),
            (Err(err), _) | (_, Err(err)) => {
                warn(format!("failed to load TLS: {err}"));
                None
            }
        }
    }
}

fn or_warn<T>(name: &str, res: Result<T, String>) -> Option<T> {
    res.map_err(|err| warn(format!("invalid value for {name}: {err}")))
        .ok()
}

fn read(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("open {path}: {err}"))
}

fn load_roots(path: &str) -> Result<String, String> {
    let pem = read(path)?;
    if has_certs(&pem) {
        Ok(pem)
    } else {
        Err("failed to append certificate to the cert pool".to_owned())
    }
}

fn load_identity(cert: &str, key: &str) -> Result<Identity, String> {
    Identity::new(read(cert)?, read(key)?)
}

fn parse_timeout(value: &str) -> Result<Duration, &'static str> {
    let millis: i64 = value
        .parse()
        .map_err(|_| "invalid duration: expected integer milliseconds")?;
    let millis = u64::try_from(millis).map_err(|_| "timeout must be non-negative")?;
    Ok(Duration::from_millis(millis))
}

fn parse_header(header: &str) -> Result<(&str, Vec<u8>), &'static str> {
    let (key, value) = header
        .split_once('=')
        .ok_or("invalid header: missing key=value separator")?;

    let key = key.trim();
    let is_token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if key.is_empty() || !key.bytes().all(is_token) {
        return Err("invalid header key");
    }

    let value = path_unescape(value.trim()).ok_or("invalid header value")?;
    Ok((key, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(signal: Signal, protocol: Protocol, pairs: &[(&str, &str)]) -> Settings {
        Settings::new(
            signal,
            protocol,
            None,
            &Env::from_pairs(pairs.iter().copied()),
        )
    }

    fn endpoint(signal: Signal, protocol: Protocol, pairs: &[(&str, &str)]) -> String {
        settings(signal, protocol, pairs).endpoint
    }

    const COMMON: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
    const TRACES: &str = "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT";
    const LOGS: &str = "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT";
    const INSECURE: (&str, &str) = ("OTEL_EXPORTER_OTLP_INSECURE", "true");

    #[test]
    fn grpc_endpoints() {
        use Protocol::Grpc;
        use Signal::{Logs, Traces};

        for signal in [Traces, Logs] {
            assert_eq!(endpoint(signal, Grpc, &[]), "https://localhost:4317");
            assert_eq!(endpoint(signal, Grpc, &[INSECURE]), "http://localhost:4317");
            for (value, want) in [
                ("http://c:1/ignored", "http://c:1"),
                ("https://c:1", "https://c:1"),
                ("http://c", "http://c:443"),
                ("localhost:1", "https://localhost:1"),
                ("dns:///c:1", "https://c:1"),
                ("unix:///tmp/s", "unix:///tmp/s"),
                // Not valid in Go.
                ("127.0.0.1:1", "https://localhost:4317"),
            ] {
                assert_eq!(endpoint(signal, Grpc, &[(COMMON, value)]), want, "{value}");
            }
            // The scheme wins.
            assert_eq!(
                endpoint(signal, Grpc, &[(COMMON, "https://c:1"), INSECURE]),
                "https://c:1"
            );
            assert_eq!(
                endpoint(signal, Grpc, &[(COMMON, "c:1"), INSECURE]),
                "http://c:1"
            );
        }

        assert_eq!(
            endpoint(
                Traces,
                Grpc,
                &[(COMMON, "http://a:1"), (TRACES, "http://b:1")]
            ),
            "http://b:1"
        );

        let tls = Some(Tls::default());
        let env = Env::from_pairs([(COMMON, "http://c:1")]);
        assert_eq!(
            Settings::new(Traces, Grpc, tls, &env).endpoint,
            "https://c:1"
        );
    }

    #[test]
    fn http_endpoints() {
        use Protocol::HttpProtobuf as Http;
        use Signal::{Logs, Metrics, Traces};

        assert_eq!(
            endpoint(Traces, Http, &[]),
            "https://localhost:4318/v1/traces"
        );
        assert_eq!(
            endpoint(Logs, Http, &[INSECURE]),
            "http://localhost:4318/v1/logs"
        );
        assert_eq!(
            endpoint(Metrics, Http, &[(COMMON, "http://c:1/base/")]),
            "http://c:1/base/v1/metrics"
        );
        assert_eq!(
            endpoint(Traces, Http, &[(TRACES, "http://c:1")]),
            "http://c:1/"
        );
        assert_eq!(
            endpoint(
                Traces,
                Http,
                &[(TRACES, "http://c:1/p"), (COMMON, "http://d:1")]
            ),
            "http://c:1/p"
        );
        // Only logs take an unknown scheme for an insecure one.
        assert_eq!(endpoint(Logs, Http, &[(LOGS, "x://c:1/p")]), "http://c:1/p");
        assert_eq!(
            endpoint(Traces, Http, &[(TRACES, "x://c:1/p")]),
            "https://c:1/p"
        );
    }

    #[test]
    fn other_settings() {
        let s = settings(Signal::Traces, Protocol::Grpc, &[]);
        assert!(!s.gzip && s.headers.is_empty() && s.tls.is_none());
        assert_eq!(s.timeout, DEFAULT_TIMEOUT);

        let pairs = [
            ("OTEL_EXPORTER_OTLP_HEADERS", "a=1,B+!#$%&'*-.^_`|~=%20x"),
            ("OTEL_EXPORTER_OTLP_LOGS_HEADERS", "c=1,broken"),
            ("OTEL_EXPORTER_OTLP_TRACES_HEADERS", " c = 1 ,broken"),
            ("OTEL_EXPORTER_OTLP_COMPRESSION", "GZIP"),
            ("OTEL_EXPORTER_OTLP_TRACES_COMPRESSION", "none"),
            ("OTEL_EXPORTER_OTLP_TIMEOUT", "0"),
            ("OTEL_EXPORTER_OTLP_TRACES_TIMEOUT", "-1"),
            ("OTEL_EXPORTER_OTLP_LOGS_TIMEOUT", "2500"),
        ];
        let headers = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.as_bytes().to_owned()))
                .collect::<BTreeMap<_, _>>()
        };

        let s = settings(Signal::Traces, Protocol::Grpc, &pairs);
        assert_eq!(s.headers, headers(&[("c", "1")]));
        assert!(!s.gzip);
        assert_eq!(s.timeout, NO_TIMEOUT);

        let s = settings(Signal::Logs, Protocol::Grpc, &pairs);
        assert_eq!(
            s.headers,
            headers(&[("a", "1"), ("B+!#$%&'*-.^_`|~", " x")])
        );
        assert!(s.gzip);
        assert_eq!(s.timeout, Duration::from_millis(2500));
    }

    /// Go `WithURL`: a value that is not a URL has no effect.
    #[test]
    fn invalid_endpoint_is_ignored() {
        let bad = (TRACES, "https://bad host/private-token");
        for (pairs, want) in [
            (vec![bad], "https://localhost:4318/v1/traces"),
            (vec![bad, (COMMON, "http://c:1")], "http://c:1/v1/traces"),
        ] {
            assert_eq!(
                endpoint(Signal::Traces, Protocol::HttpProtobuf, &pairs),
                want
            );
        }
    }

    #[test]
    fn no_endpoint_panics() {
        const PARTS: [&str; 11] = ["é", "[", "]", "%", ":", "/", "@", "?", "#", "a", "1"];

        let mut values = vec![String::new()];
        let mut last = values.clone();
        for _ in 0..3 {
            last = last
                .iter()
                .flat_map(|value| PARTS.map(|part| format!("{value}{part}")))
                .collect();
            values.extend_from_slice(&last);
        }

        for value in values {
            for value in [format!("https://{value}"), value] {
                for signal in [Signal::Traces, Signal::Logs] {
                    for protocol in [Protocol::Grpc, Protocol::HttpProtobuf] {
                        endpoint(signal, protocol, &[(COMMON, &value)]);
                    }
                }
            }
        }
    }

    #[test]
    fn proxies() {
        let proxy = |endpoint: &str| {
            let pairs = [
                ("HTTP_PROXY", "http://proxy:1"),
                ("https_proxy", "http://proxy:2"),
                ("NO_PROXY", "a,b"),
                (COMMON, endpoint),
            ];
            let proxy = settings(Signal::Traces, Protocol::HttpProtobuf, &pairs).proxy;
            assert!(proxy.iter().all(|proxy| proxy.exceptions == "a,b"));
            proxy.map(|proxy| proxy.url)
        };
        assert_eq!(proxy("http://c:1").unwrap(), "http://proxy:1");
        assert_eq!(proxy("https://c:1").unwrap(), "http://proxy:2");
        for local in ["http://localhost:1", "http://127.0.0.2:1", "http://[::1]:1"] {
            assert_eq!(proxy(local), None);
        }
    }
}
