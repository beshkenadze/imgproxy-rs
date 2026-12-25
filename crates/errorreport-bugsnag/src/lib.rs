//! Port of the Go `errorreport/bugsnag` package. The requests of the Go SDK
//! are written by hand: Bugsnag has no SDK for Rust.

mod config;
mod payload;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use http::Request;
use http::header::CONTENT_TYPE;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::{Capacity, Delivery, Report};
use imgproxy_meta::Value;
use jiff::Timestamp;

pub use config::Config;
use payload::PayloadBuilder;

/// What Go `http.DefaultTransport` allows for a connection. The Go SDK has no
/// other limit.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

// Go sends the report inside the request that failed, so it needs none of these.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const QUEUE_SIZE: usize = 1000;
const CONCURRENCY: usize = 16;

pub struct Reporter {
    delivery: Delivery<Report>,
}

impl Reporter {
    /// `None` if no key is set.
    pub fn new(config: &Config) -> Result<Option<Self>> {
        config.validate()?;

        if config.key.is_empty() {
            return Ok(None);
        }

        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(Error::new)?;
        let sender = Arc::new(Sender {
            client,
            endpoint: config.notify_endpoint(),
            key: config.key.clone(),
            payloads: PayloadBuilder::new(config),
        });

        let delivery = Delivery::start(
            "bugsnag",
            Capacity::Unfinished(QUEUE_SIZE),
            CONCURRENCY,
            move || {
                move |report| {
                    let sender = Arc::clone(&sender);
                    async move {
                        if let Err(err) = sender.send(&report).await {
                            tracing::warn!(error = %err, "Failed to report error to Bugsnag");
                        }
                    }
                }
            },
        )?;

        Ok(Some(Self { delivery }))
    }

    pub fn report(
        &self,
        err: &Error,
        req: Option<&Arc<Request<()>>>,
        meta: &HashMap<String, Value>,
    ) {
        if let Err(err) = self.delivery.push(Report::new(err, req, meta)) {
            tracing::warn!(error = %err, "Failed to report error to Bugsnag");
        }
    }

    /// Waits up to 5 seconds until the reports are sent. Go has nothing to wait
    /// for here.
    pub fn close(&self) {
        self.delivery.flush(Some(CLOSE_TIMEOUT));
    }
}

struct Sender {
    client: reqwest::Client,
    endpoint: String,
    key: String,
    payloads: PayloadBuilder,
}

impl Sender {
    async fn send(&self, report: &Report) -> Result<()> {
        tracing::debug!(source = "bugsnag", "notifying bugsnag: {}", report.err);

        if self.key.len() != 32 {
            return Err(deliver_error(format_args!(
                "invalid api key: '{}'",
                self.key
            )));
        }

        let response = self
            .client
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header("Bugsnag-Api-Key", &self.key)
            .header("Bugsnag-Payload-Version", payload::VERSION)
            .header(
                "Bugsnag-Sent-At",
                Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
            )
            .body(self.payloads.build(report).to_string())
            .send()
            .await
            .map_err(deliver_error)?;

        if response.status() != http::StatusCode::OK {
            return Err(deliver_error(format_args!(
                "Got HTTP {}",
                response.status()
            )));
        }
        Ok(())
    }
}

fn deliver_error(err: impl std::fmt::Display) -> Error {
    Error::text(format!("bugsnag/payload.deliver: {err}"))
}
