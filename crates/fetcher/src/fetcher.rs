use std::sync::Arc;

use http::header::{HeaderMap, HeaderValue, USER_AGENT};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_fetcher_transport::{
    self as transport, Context, RoundTripper, Transport, Url, escape_url,
};
use imgproxy_httpheaders as httpheaders;

use crate::client::add_cookies;
use crate::errors::{new_request_error, new_request_scheme_error};
use crate::{Config, Request};

/// The part of Go's `http.CookieJar` that a request needs: the cookies of the
/// client that go to the source.
pub trait CookieJar {
    /// Returns the cookies to send to `url` as `name=value` pairs.
    fn cookies(&self, url: &Url) -> Vec<String>;
}

/// Creates requests to the sources. A clone is cheap and shares the connections.
#[derive(Clone)]
pub struct Fetcher {
    pub(crate) transport: Arc<Transport>,
    pub(crate) config: Arc<Config>,
}

impl Fetcher {
    pub async fn new(config: Config, env: &Env) -> Result<Self> {
        config.validate()?;

        Ok(Self {
            transport: Arc::new(Transport::new(&config.transport, env).await?),
            config: Arc::new(config),
        })
    }

    /// Returns the path of the source URL without the query and the fragment.
    pub fn source_path(&self, raw_url: &str) -> String {
        transport::source_path(raw_url, &self.config.transport.source_url_query_separator)
    }

    /// Creates a request and starts the download timeout. The request and the
    /// reading of its response end with `ctx`, for the same reason: a deadline
    /// of the caller is a timeout here too. `header` replaces the default
    /// headers of the request.
    pub fn build_request(
        &self,
        ctx: &Context,
        url: &str,
        header: &HeaderMap,
        jar: Option<&dyn CookieJar>,
    ) -> Result<Request> {
        let url = Url::parse(&escape_url(url))
            .map_err(|err| new_request_error(Error::new(err)))?
            .without_empty_port();

        if !self.transport.is_protocol_registered(url.scheme()) {
            return Err(new_request_scheme_error(url.scheme()));
        }

        // The header utilities work on the requests of the `http` crate.
        let mut req = http::Request::new(());
        if let Some(jar) = jar {
            add_cookies(req.headers_mut(), jar.cookies(&url));
        }
        req.headers_mut().insert(
            USER_AGENT,
            HeaderValue::from_str(&self.config.user_agent).map_err(Error::new)?,
        );
        httpheaders::copy_to_request(header, &mut req);

        // Go starts the timeout first and cancels it on the errors above.
        let ctx = ctx.with_timeout(self.config.download_timeout.unsigned_abs());

        Ok(Request::new(
            self.clone(),
            transport::Request {
                ctx,
                url,
                headers: req.into_parts().0.headers,
            },
        ))
    }

    /// Registers a custom protocol with the transport of the fetcher.
    /// Intended mainly for tests.
    pub fn register_protocol(&self, scheme: &str, rt: Arc<dyn RoundTripper>) {
        self.transport.register_protocol(scheme, rt);
    }
}
