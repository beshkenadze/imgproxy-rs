//! Port of Go's `http.ProxyFromEnvironment` (`golang.org/x/net/http/httpproxy`).
//! The matcher of `reqwest` differs from it: it reads `ALL_PROXY` and the system
//! settings, and knows neither ports in `NO_PROXY` nor the loopback exception.

use std::net::IpAddr;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use ipnet::IpNet;

use crate::Url;

#[derive(Clone, Debug, Default)]
pub struct ProxyConfig {
    pub http_proxy: String,
    pub https_proxy: String,
    pub no_proxy: String,
    /// The process is a CGI handler, so `HTTP_PROXY` can come from a client.
    pub cgi: bool,
}

impl ProxyConfig {
    pub fn load_from_env(env: &Env) -> Self {
        let get_any = |names: [&str; 2]| {
            names
                .iter()
                .filter_map(|name| env.get(name))
                .find(|value| !value.is_empty())
                .unwrap_or_default()
                .to_owned()
        };

        Self {
            http_proxy: get_any(["HTTP_PROXY", "http_proxy"]),
            https_proxy: get_any(["HTTPS_PROXY", "https_proxy"]),
            no_proxy: get_any(["NO_PROXY", "no_proxy"]),
            cgi: env.get("REQUEST_METHOD").is_some_and(|v| !v.is_empty()),
        }
    }
}

/// A proxy that the client can use, or the reason why it cannot. The reason
/// must fail the request: without it the client would connect directly.
type Proxy = std::result::Result<reqwest::Url, String>;

pub(super) struct Proxies {
    http: Option<Proxy>,
    https: Option<Proxy>,
    cgi: bool,
    no_proxy: Vec<Matcher>,
}

impl Proxies {
    pub(super) fn new(config: &ProxyConfig) -> Self {
        Self {
            http: parse_proxy(&config.http_proxy),
            https: parse_proxy(&config.https_proxy),
            cgi: config.cgi,
            no_proxy: config
                .no_proxy
                .split(',')
                .filter_map(Matcher::parse)
                .collect(),
        }
    }

    pub(super) fn for_scheme(&self, scheme: &str) -> Option<&Proxy> {
        match scheme {
            "https" => self.https.as_ref(),
            "http" => self.http.as_ref(),
            _ => None,
        }
    }

    /// `port` is the port as it is spelled in the source URL: Go does not
    /// normalize it, so `NO_PROXY=host:80` does not match `host:080`.
    pub(super) fn for_url(&self, url: &reqwest::Url, port: &str) -> Result<Option<&reqwest::Url>> {
        let proxy = self.for_scheme(url.scheme());
        if proxy.is_some() && self.cgi && url.scheme() == "http" {
            return Err(Error::text(
                "refusing to use HTTP_PROXY value in CGI environment; \
                 see golang.org/s/cgihttpproxy",
            ));
        }

        match proxy {
            Some(proxy) if self.use_proxy(url, port) => proxy
                .as_ref()
                .map(Some)
                .map_err(|err| Error::text(err.clone())),
            _ => Ok(None),
        }
    }

    fn use_proxy(&self, url: &reqwest::Url, port: &str) -> bool {
        let host = url.host_str().unwrap_or_default();
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let port = match port {
            "" if url.scheme() == "https" => "443",
            "" => "80",
            port => port,
        };

        if host == "localhost" {
            return false;
        }

        let ip = host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
        if ip.is_some_and(|ip| ip.is_loopback()) {
            return false;
        }

        !self.no_proxy.iter().any(|m| m.matches(host, port, ip))
    }
}

/// Go ignores an invalid address of a proxy.
fn parse_proxy(proxy: &str) -> Option<Proxy> {
    if proxy.is_empty() {
        return None;
    }

    let url = match Url::parse(proxy) {
        Ok(url) if !url.scheme().is_empty() && !url.host().is_empty() => url,
        // The scheme is optional.
        res => Url::parse(&format!("http://{proxy}")).or(res).ok()?,
    };

    let scheme = match url.scheme() {
        scheme @ ("http" | "https") => scheme,
        // The proxy resolves the hosts, as in Go.
        "socks5" | "socks5h" => "socks5h",
        scheme => return Some(Err(format!("proxyconnect tcp: unknown scheme {scheme:?}"))),
    };

    let user = url
        .user()
        .map(|user| format!("{user}@"))
        .unwrap_or_default();
    let raw = format!("{scheme}://{user}{}", url.host());

    Some(match reqwest::Url::parse(&raw) {
        Ok(url) if url.has_host() => Ok(url),
        _ => Err("proxyconnect tcp: invalid proxy address".to_owned()),
    })
}

/// An entry of `NO_PROXY`. An empty port matches any port.
#[derive(Debug, PartialEq)]
enum Matcher {
    All,
    Cidr(IpNet),
    Ip(IpAddr, String),
    Domain {
        /// Starts with a dot.
        suffix: String,
        port: String,
        /// The entry matches the domain itself and not only its subdomains.
        match_host: bool,
    },
}

impl Matcher {
    fn parse(entry: &str) -> Option<Self> {
        let entry = entry.trim().to_lowercase();

        if entry == "*" {
            return Some(Self::All);
        }
        if let Ok(net) = entry.parse() {
            return Some(Self::Cidr(net));
        }

        let (host, port) = split_host_port(&entry).unwrap_or((&entry, ""));
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Some(Self::Ip(ip.to_canonical(), port.to_owned()));
        }

        let host = host
            .strip_prefix('*')
            .filter(|h| h.starts_with('.'))
            .unwrap_or(host);
        let (domain, match_host) = match host.strip_prefix('.') {
            Some(domain) => (domain, false),
            None => (host, true),
        };
        if host.is_empty() {
            return None;
        }

        let domain = if domain.is_ascii() {
            domain.to_owned()
        } else {
            url::Host::parse(domain).map_or_else(|_| domain.to_owned(), |host| host.to_string())
        };

        Some(Self::Domain {
            suffix: format!(".{domain}"),
            port: port.to_owned(),
            match_host,
        })
    }

    fn matches(&self, host: &str, port: &str, ip: Option<IpAddr>) -> bool {
        let port_matches = |p: &str| p.is_empty() || p == port;

        match self {
            Self::All => true,
            Self::Cidr(net) => ip.is_some_and(|ip| net.contains(&ip)),
            Self::Ip(expected, p) => ip == Some(*expected) && port_matches(p),
            Self::Domain {
                suffix,
                port,
                match_host,
            } => {
                ip.is_none()
                    && (host.ends_with(suffix.as_str()) || (*match_host && host == &suffix[1..]))
                    && port_matches(port)
            }
        }
    }
}

/// Go `net.SplitHostPort`: returns `None` if there is no port.
fn split_host_port(s: &str) -> Option<(&str, &str)> {
    if let Some(rest) = s.strip_prefix('[') {
        return rest.split_once("]:");
    }

    s.split_once(':').filter(|(_, port)| !port.contains(':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxies(pairs: &[(&str, &str)]) -> Proxies {
        Proxies::new(&ProxyConfig::load_from_env(&Env::from_pairs(
            pairs.iter().copied(),
        )))
    }

    fn proxy_for(proxies: &Proxies, url: &str) -> Option<String> {
        let source = Url::parse(url).unwrap();
        let url = reqwest::Url::parse(url).unwrap();
        let proxy = proxies.for_url(&url, source.port()).unwrap();
        proxy.map(ToString::to_string)
    }

    #[test]
    fn proxy_depends_on_the_scheme() {
        let p = proxies(&[
            ("HTTP_PROXY", "proxy:3128"),
            ("https_proxy", "socks5://user:pass@proxy"),
            ("ALL_PROXY", "http://unused"),
        ]);

        assert_eq!(
            proxy_for(&p, "http://example.com/").as_deref(),
            Some("http://proxy:3128/")
        );
        assert_eq!(
            proxy_for(&p, "https://example.com/").as_deref(),
            Some("socks5h://user:pass@proxy")
        );
        for url in [
            "http://localhost/",
            "http://127.0.0.1:81/",
            "https://[::1]/",
        ] {
            assert_eq!(proxy_for(&p, url), None, "{url}");
        }

        assert_eq!(proxy_for(&proxies(&[]), "http://example.com/"), None);
        assert_eq!(
            proxy_for(&proxies(&[("HTTP_PROXY", "%zz")]), "http://example.com/"),
            None,
        );
    }

    #[test]
    fn unusable_proxies_fail_the_request() {
        let url = reqwest::Url::parse("http://example.com/").unwrap();

        for env in [
            &[("HTTP_PROXY", "ftp://proxy")][..],
            &[("HTTP_PROXY", "a b")],
            &[("HTTP_PROXY", "proxy"), ("REQUEST_METHOD", "GET")],
        ] {
            proxies(env).for_url(&url, "").unwrap_err();
        }
    }

    #[test]
    fn no_proxy() {
        for (no_proxy, url, is_proxied) in [
            ("*", "http://example.com/", false),
            ("other.com, example.com", "http://example.com/", false),
            ("example.com", "http://sub.example.com/", false),
            ("example.com", "http://notexample.com/", true),
            (".example.com", "http://example.com/", true),
            (".example.com", "http://sub.example.com/", false),
            ("*.example.com", "http://example.com/", true),
            ("*.example.com", "http://sub.example.com/", false),
            ("example.com:80", "http://example.com/", false),
            ("example.com:80", "http://example.com:81/", true),
            ("example.com:80", "http://example.com:/", false),
            ("example.com:80", "http://example.com:080/", true),
            ("example.com:080", "http://example.com:080/", false),
            ("example.com:080", "http://example.com:80/", true),
            ("10.0.0.1:8080", "http://10.0.0.1:08080/", true),
            ("[fd00::1]:8080", "http://[fd00::1]:08080/", true),
            ("EXAMPLE.com", "http://example.COM/", false),
            ("пример.рф", "http://xn--e1afmkfd.xn--p1ai/", false),
            ("10.0.0.0/8", "http://10.1.2.3/", false),
            ("10.0.0.0/8", "http://11.1.2.3/", true),
            ("10.1.2.3", "http://10.1.2.3/", false),
            ("10.1.2.3:81", "http://10.1.2.3/", true),
            ("[fd00::1]:80", "http://[fd00::1]/", false),
            ("fd00::/8", "http://[fd00::1]/", false),
            ("1.2.3", "http://1.2.3.4/", true),
            (" , :80", "http://example.com/", true),
        ] {
            let p = proxies(&[("HTTP_PROXY", "proxy"), ("NO_PROXY", no_proxy)]);
            assert_eq!(
                proxy_for(&p, url).is_some(),
                is_proxied,
                "{no_proxy:?} {url}"
            );
        }
    }
}
