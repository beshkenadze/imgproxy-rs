//! Port of the Go `errorreport/sentry` package, on the official Sentry SDK for
//! Rust, without its global hub.

mod config;
mod dsn;
mod event;
#[cfg(test)]
mod tests;
mod transport;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use http::Request;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::{Capacity, Delivery, Report};
use imgproxy_meta::Value;
use sentry::{Client, ClientOptions, Transport};

pub use config::Config;
use dsn::Dsn;
use event::EventBuilder;
use transport::{Outbox, Sender};

const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

/// The transport queue of the Go SDK: it drops the event that finds it full.
///
/// Its ring buffer of 100, which drops the oldest event, comes before this
/// queue. It is emptied at once and can overflow only in a burst that is faster
/// than the scheduler, so it is left out.
const QUEUE_SIZE: usize = 1000;

pub struct Reporter {
    delivery: Delivery<Report>,
}

impl Reporter {
    /// `None` if no DSN is set.
    pub fn new(config: &Config) -> Result<Option<Self>> {
        config.validate()?;

        if config.dsn.is_empty() {
            return Ok(None);
        }

        let sender = Arc::new(Sender::new(&Dsn::parse(&config.dsn)?)?);
        let outbox = Arc::new(Outbox::default());
        let client = new_client(Arc::clone(&outbox));
        let events = EventBuilder::new(config);

        // The event is made on the thread: resolving the stack takes time.
        let delivery = Delivery::start("sentry", Capacity::Waiting(QUEUE_SIZE), 1, move || {
            move |report: Report| {
                if !sender.is_limited() {
                    client.capture_event(events.build(&report), None);
                }

                let envelopes = outbox.take();
                let sender = Arc::clone(&sender);
                async move {
                    for envelope in envelopes {
                        sender.send(envelope).await;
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
            tracing::warn!(error = %err, "Failed to report error to Sentry");
        }
    }

    /// Waits up to 5 seconds until the events are sent.
    pub fn close(&self) {
        self.delivery.flush(Some(FLUSH_TIMEOUT));
    }
}

fn new_client(outbox: Arc<Outbox>) -> Client {
    let transport = move |_: &ClientOptions| -> Arc<dyn Transport> { outbox.clone() };

    let mut options = ClientOptions::default();
    // Without a DSN the client is disabled. The sender uses the real one.
    options.dsn = "https://key@localhost/1".parse().ok();
    options.user_agent = event::USER_AGENT.into();
    options.transport = Some(Arc::new(transport));
    Client::with_options(options)
}
