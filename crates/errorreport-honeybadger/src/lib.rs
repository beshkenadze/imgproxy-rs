//! Port of the Go `errorreport/honeybadger` package. The requests of the Go SDK
//! are written by hand: the official SDK for Rust cannot send CGI data.

mod config;
mod notice;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use http::Request;
use http::header::{ACCEPT, CONTENT_TYPE};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::{Capacity, Delivery, Report};
use imgproxy_meta::Value;

pub use config::Config;
use notice::NoticeBuilder;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

const QUEUE_SIZE: usize = 100;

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

        let mut client = reqwest::Client::builder().connect_timeout(CONNECT_TIMEOUT);
        if !config.timeout.is_zero() {
            client = client.timeout(config.timeout);
        }

        let sender = Arc::new(Sender {
            client: client.build().map_err(Error::new)?,
            url: notices_url(&config.endpoint)?,
            key: config.key.clone(),
            notices: NoticeBuilder::new(config),
        });

        let delivery =
            Delivery::start("honeybadger", Capacity::Waiting(QUEUE_SIZE), 1, move || {
                move |report| {
                    let sender = Arc::clone(&sender);
                    async move {
                        if let Err(err) = sender.send(&report).await {
                            tracing::warn!(
                                source = "honeybadger",
                                "worker processing error: {err}"
                            );
                        }
                    }
                }
            })?;

        Ok(Some(Self { delivery }))
    }

    pub fn report(
        &self,
        err: &Error,
        req: Option<&Arc<Request<()>>>,
        meta: &HashMap<String, Value>,
    ) {
        if let Err(err) = self.delivery.push(Report::new(err, req, meta)) {
            tracing::warn!(error = %err, "Failed to report error to Honeybadger");
        }
    }

    /// Waits until the reports are sent.
    pub fn close(&self) {
        self.delivery.flush(None);
    }
}

/// Go replaces the whole path of the endpoint.
fn notices_url(endpoint: &str) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(endpoint).map_err(Error::new)?;
    url.set_path("v1/notices");
    Ok(url)
}

struct Sender {
    client: reqwest::Client,
    url: reqwest::Url,
    key: String,
    notices: NoticeBuilder,
}

impl Sender {
    async fn send(&self, report: &Report) -> Result<()> {
        let response = self
            .client
            .post(self.url.clone())
            .header("X-API-Key", &self.key)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .body(self.notices.build(report).to_string())
            .send()
            .await
            .map_err(Error::new)?;

        let status = response.status().as_u16();
        let message = match status {
            200 | 201 => return Ok(()),
            429 | 503 => "Rate exceeded: slow down!".to_owned(),
            402 => "Payment required: expired trial or credit card?".to_owned(),
            403 => "Unauthorized: bad API key?".to_owned(),
            _ => format!(
                "request failed status={status} expected=201 message={:?}",
                response.text().await.unwrap_or_default()
            ),
        };
        Err(Error::text(message))
    }
}
