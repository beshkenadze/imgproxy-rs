//! Port of the Go `storage/abs` package.

mod client;
mod config;
mod container;
mod credential;
mod reader;
mod shared_key;

use imgproxy_base::errctx::Result;
use imgproxy_env::Env;

use client::{Auth, Client};
use credential::DefaultCredential;
use shared_key::SharedKey;

pub use config::{Config, ConfigDesc};

pub struct Storage {
    config: Config,
    client: Client,
}

impl Storage {
    /// The requests for tokens do not go through `client`, as in Go.
    pub fn new(config: &Config, client: reqwest::Client, env: &Env) -> Result<Self> {
        config.validate()?;

        let endpoint = match config.endpoint.as_str() {
            "" => format!("https://{}.blob.core.windows.net", config.name),
            endpoint => endpoint.to_owned(),
        };

        let auth = if config.key.is_empty() {
            Auth::Default(DefaultCredential::new(env)?)
        } else {
            Auth::SharedKey(SharedKey::new(&config.name, &config.key)?)
        };

        Ok(Self {
            config: config.clone(),
            client: Client::new(client, &endpoint, auth)?,
        })
    }
}
