use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use async_trait::async_trait;
use http::Response;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_storage::{Body, Reader};
use imgproxy_storage_abs as abs;
use imgproxy_storage_fs as fs;
use imgproxy_storage_gcs as gcs;
use imgproxy_storage_s3 as s3;
use imgproxy_storage_swift as swift;

use crate::round_tripper::BoundToContext;
use crate::{
    Config, Request, RoundTripper, SCHEME_AZURE, SCHEME_GCS, SCHEME_HTTP, SCHEME_HTTPS,
    SCHEME_LOCAL, SCHEME_S3, SCHEME_SWIFT, StorageRoundTripper, generichttp,
};

/// Sends every request through the transport registered for its scheme.
pub struct Transport {
    schemes: RwLock<HashMap<String, Arc<dyn RoundTripper>>>,
}

impl Transport {
    /// Fails if an enabled storage cannot start: Swift logs in here.
    pub async fn new(config: &Config, env: &Env) -> Result<Self> {
        config.validate()?;

        let http: Arc<dyn RoundTripper> =
            Arc::new(generichttp::HttpTransport::new(true, &config.http)?);

        let transport = Self {
            schemes: RwLock::new(HashMap::from([
                (SCHEME_HTTP.to_owned(), http.clone()),
                (SCHEME_HTTPS.to_owned(), http),
            ])),
        };
        transport.register_all_protocols(config, env).await?;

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

    async fn register_all_protocols(&self, config: &Config, env: &Env) -> Result<()> {
        let sep = &config.source_url_query_separator;

        if !config.local.root.is_empty() {
            let storage = Arc::new(fs::Storage::new(&config.local)?);
            self.register_protocol(
                SCHEME_LOCAL,
                Arc::new(StorageRoundTripper::new(storage, sep)),
            );
        }

        let client = || generichttp::storage_client(&config.http);

        if config.s3_enabled {
            let storage = s3::Storage::new(&config.s3, client()?, env).await?;
            self.register_cloud_storage(SCHEME_S3, storage, sep);
        }
        if config.gcs_enabled {
            let storage = gcs::Storage::new(&config.gcs, client()?, env)?;
            self.register_cloud_storage(SCHEME_GCS, storage, sep);
        }
        if config.abs_enabled {
            let storage = abs::Storage::new(&config.abs, client()?, env)?;
            self.register_cloud_storage(SCHEME_AZURE, storage, sep);
        }
        if config.swift_enabled {
            let storage = swift::Storage::new(&config.swift, client()?).await?;
            self.register_cloud_storage(SCHEME_SWIFT, storage, sep);
        }

        Ok(())
    }

    fn register_cloud_storage(&self, scheme: &str, storage: impl Reader + 'static, sep: &str) {
        let storage = Arc::new(BoundToContext(storage));
        self.register_protocol(scheme, Arc::new(StorageRoundTripper::new(storage, sep)));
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
