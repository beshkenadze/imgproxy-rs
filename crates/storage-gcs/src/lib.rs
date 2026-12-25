//! Port of the Go `storage/gcs` package.

mod auth;
mod client;
mod config;
mod error;
mod reader;

use std::sync::Arc;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use reqwest::Url;

use auth::Auth;
use client::Client;

pub use config::{Config, ConfigDesc};

const DEFAULT_ENDPOINT: &str = "https://storage.googleapis.com/storage/v1/";
const READ_ONLY_SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_only";
const READ_WRITE_SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_write";

pub struct Storage {
    config: Config,
    client: Client,
}

impl Storage {
    /// The requests for tokens do not go through `client`, as in Go.
    pub fn new(config: &Config, client: reqwest::Client, env: &Env) -> Result<Self> {
        config.validate()?;

        let auth = if config.test_no_auth {
            tracing::warn!("GCS storage: authentication disabled");
            Auth::None
        } else {
            let scope = if config.read_only {
                READ_ONLY_SCOPE
            } else {
                READ_WRITE_SCOPE
            };
            Auth::new(&config.key, scope, env)
                .map_err(|err| err.with_prefix("error creating GCS transport"))?
        };

        Ok(Self {
            config: config.clone(),
            client: Client {
                http: client,
                auth: Arc::new(auth),
                base_url: base_url(&config.endpoint, env)
                    .map_err(|err| err.with_prefix("can't create GCS client"))?,
            },
        })
    }
}

fn base_url(endpoint: &str, env: &Env) -> Result<String> {
    let emulator = env.get("STORAGE_EMULATOR_HOST").unwrap_or_default();

    let endpoint = if !endpoint.is_empty() {
        endpoint.to_owned()
    } else if emulator.is_empty() {
        DEFAULT_ENDPOINT.to_owned()
    } else if emulator.contains("://") {
        emulator.to_owned()
    } else {
        format!("http://{emulator}")
    };

    let origin = Url::parse(&endpoint).ok().map(|url| url.origin());
    match origin {
        Some(origin) if origin.is_tuple() => Ok(origin.ascii_serialization()),
        _ => Err(Error::text(format!(
            "supplied endpoint {endpoint:?} is not valid"
        ))),
    }
}
