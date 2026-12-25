//! Port of the Go `errorreport/airbrake` package. The requests of `gobrake` are
//! written by hand: Airbrake has no maintained SDK for Rust.

mod config;
mod git;
mod notice;
mod notifier;
mod remote_config;
#[cfg(test)]
mod tests;

use std::backtrace::Backtrace;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use http::Request;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::{Capacity, Delivery, Report};
use imgproxy_meta::Value;

pub use config::Config;
use notifier::Notifier;

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const QUEUE_SIZE: usize = 1000;

struct Job {
    report: Report,
    /// `gobrake` does not recognize the stack of an imgproxy error and sends
    /// the stack of the reporting call.
    stack: Backtrace,
}

pub struct Reporter {
    delivery: Delivery<Job>,
    closed: AtomicBool,
}

impl Reporter {
    /// `None` if no project key is set.
    pub fn new(config: &Config) -> Result<Option<Self>> {
        config.validate()?;

        if config.project_key.is_empty() {
            return Ok(None);
        }

        let notifier = Arc::new(Notifier::new(config)?);
        let concurrency = 2 * thread::available_parallelism().map_or(1, usize::from);

        let delivery = Delivery::start(
            "airbrake",
            Capacity::Unfinished(QUEUE_SIZE),
            concurrency,
            move || {
                tokio::spawn(remote_config::poll(Arc::clone(&notifier)));

                move |job: Job| {
                    let notifier = Arc::clone(&notifier);
                    async move {
                        if let Err(err) = notifier.send(job.report, job.stack).await {
                            tracing::warn!(
                                source = "airbrake",
                                "sendNotice failed reporting notice: {err}"
                            );
                        }
                    }
                }
            },
        )?;

        Ok(Some(Self {
            delivery,
            closed: AtomicBool::new(false),
        }))
    }

    pub fn report(
        &self,
        err: &Error,
        req: Option<&Arc<Request<()>>>,
        meta: &HashMap<String, Value>,
    ) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }

        let job = Job {
            report: Report::new(err, req, meta),
            stack: Backtrace::force_capture(),
        };
        if let Err(err) = self.delivery.push(job) {
            tracing::warn!(error = %err, "Failed to report error to Airbrake");
        }
    }

    /// Waits up to 5 seconds until the notices are sent. Later reports are
    /// ignored.
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.delivery.flush(Some(CLOSE_TIMEOUT));
        }
    }
}
