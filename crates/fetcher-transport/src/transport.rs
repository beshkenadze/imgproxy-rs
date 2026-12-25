use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use async_trait::async_trait;
use http::Response;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_storage::Body;
use imgproxy_storage_fs as fs;

use crate::{
    Config, Request, RoundTripper, SCHEME_HTTP, SCHEME_HTTPS, SCHEME_LOCAL, StorageRoundTripper,
    generichttp,
};

/// Sends every request through the transport registered for its scheme.
pub struct Transport {
    schemes: RwLock<HashMap<String, Arc<dyn RoundTripper>>>,
}

impl Transport {
    pub fn new(config: &Config) -> Result<Self> {
        config.validate()?;

        let http: Arc<dyn RoundTripper> =
            Arc::new(generichttp::HttpTransport::new(true, &config.http)?);

        let transport = Self {
            schemes: RwLock::new(HashMap::from([
                (SCHEME_HTTP.to_owned(), http.clone()),
                (SCHEME_HTTPS.to_owned(), http),
            ])),
        };
        transport.register_all_protocols(config)?;

        Ok(transport)
    }

    /// Registers the transport for the scheme, in place of the existing one.
    pub fn register_protocol(&self, scheme: &str, rt: Arc<dyn RoundTripper>) {
        self.schemes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(scheme.to_owned(), rt);

        tracing::info!(
            scheme,
            "Source URL scheme registered, you can now use {scheme}:// source URLs"
        );
    }

    pub fn is_protocol_registered(&self, scheme: &str) -> bool {
        self.get(scheme).is_some()
    }

    fn get(&self, scheme: &str) -> Option<Arc<dyn RoundTripper>> {
        self.schemes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(scheme)
            .cloned()
    }

    fn register_all_protocols(&self, config: &Config) -> Result<()> {
        let sep = &config.source_url_query_separator;

        if !config.local.root.is_empty() {
            let storage = Arc::new(fs::Storage::new(&config.local)?);
            self.register_protocol(
                SCHEME_LOCAL,
                Arc::new(StorageRoundTripper::new(storage, sep)),
            );
        }

        Ok(())
    }
}

#[async_trait]
impl RoundTripper for Transport {
    async fn round_trip(&self, req: &Request) -> Result<Response<Body>> {
        let scheme = req.url.scheme();

        let Some(rt) = self.get(scheme) else {
            return Err(Error::text(format!(
                "unsupported protocol scheme {scheme:?}"
            )));
        };

        rt.round_trip(req).await
    }
}
