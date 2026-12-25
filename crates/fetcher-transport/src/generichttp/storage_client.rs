use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use futures_util::future::BoxFuture;
use imgproxy_base::errctx::{Error, Result};
use tower::{BoxError, Layer, Service};

use super::proxy::Proxies;
use super::{Config, build_client};

/// Go `http.Client` fails at the tenth redirect.
const MAX_REDIRECTS: usize = 9;

tokio::task_local! {
    /// Why the current connection attempt cannot use its proxy.
    static PROXY_ERROR: Mutex<Option<Error>>;
}

/// The client of the cloud storages: Go `generichttp.New(false, ...)` in an
/// `http.Client`. Networks are not verified.
pub(crate) fn storage_client(config: &Config) -> Result<reqwest::Client> {
    config.validate()?;

    let config = Arc::new(config.clone());
    let proxies = Proxies::new(&config.proxy);

    let proxy = reqwest::Proxy::custom(move |url| {
        let port = url.port().map(|port| port.to_string()).unwrap_or_default();

        match proxies.for_url(url, &port) {
            Ok(proxy) => proxy.cloned(),
            Err(err) => {
                let _ = PROXY_ERROR.try_with(|error| {
                    *error.lock().unwrap_or_else(PoisonError::into_inner) = Some(err);
                });
                // The function cannot fail. Without a proxy the client would
                // connect directly, and nothing listens on this address.
                reqwest::Url::parse("http://127.0.0.1:0").ok()
            }
        }
    });

    build_client(false, &config, |builder| {
        builder
            .proxy(proxy)
            .connector_layer(FailOnProxyError)
            .referer(true)
            .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
    })
}

/// Fails a connection attempt with the error of its proxy.
#[derive(Clone)]
struct FailOnProxyError;

impl<S> Layer<S> for FailOnProxyError {
    type Service = Connector<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Connector(inner)
    }
}

#[derive(Clone)]
struct Connector<S>(S);

impl<S, T> Service<T> for Connector<S>
where
    S: Service<T, Error = BoxError> + Clone + Send + 'static,
    S::Future: Send,
    T: Send + 'static,
{
    type Response = S::Response;
    type Error = BoxError;
    type Future = BoxFuture<'static, std::result::Result<S::Response, BoxError>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<std::result::Result<(), BoxError>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, target: T) -> Self::Future {
        // The clone is not ready, the service that was polled is.
        let clone = self.0.clone();
        let mut inner = std::mem::replace(&mut self.0, clone);

        Box::pin(PROXY_ERROR.scope(Mutex::default(), async move {
            let res = inner.call(target).await;

            let error = PROXY_ERROR.with(|error| {
                let mut error = error.lock().unwrap_or_else(PoisonError::into_inner);
                error.take()
            });
            match error {
                Some(err) => Err(io::Error::from(err).into()),
                None => res,
            }
        }))
    }
}
