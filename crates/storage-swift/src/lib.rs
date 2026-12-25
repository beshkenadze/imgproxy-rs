//! Port of the Go `storage/swift` package and of the part of
//! `github.com/ncw/swift` that it uses.

mod auth;
mod config;
mod connection;
mod error;
mod reader;

use imgproxy_base::errctx::{Error, Result};

use connection::Connection;

pub use config::{Config, ConfigDesc};

pub struct Storage {
    config: Config,
    connection: Connection,
}

impl Storage {
    /// Logs in, so it fails if the server does not answer.
    pub async fn new(config: &Config, client: reqwest::Client) -> Result<Self> {
        config.validate()?;

        let mut config = config.clone();
        let defaults = Config::default();
        if config.connect_timeout.is_zero() {
            config.connect_timeout = defaults.connect_timeout;
        }
        if config.timeout.is_zero() {
            config.timeout = defaults.timeout;
        }

        let connection = Connection::new(&config, client);
        connection
            .authenticate()
            .await
            .map_err(|err| Error::new(err).with_prefix("swift authentication failed"))?;

        Ok(Self { config, connection })
    }
}
