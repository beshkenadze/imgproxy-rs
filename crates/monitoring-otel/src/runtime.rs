//! Where the exports run. The runtime of the caller can be blocked by the very
//! log line that waits for its export, so the exporters have their own one.

use std::pin::pin;
use std::task::Poll;
use std::thread;
use std::time::Duration;

use imgproxy_base::errctx::{Error, Result};
use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
use tokio::runtime::{Builder, Handle};
use tokio_util::sync::{CancellationToken, DropGuard};

#[derive(Clone, Debug)]
pub(crate) struct Exports {
    runtime: Handle,
    stopped: CancellationToken,
}

impl Exports {
    /// The runtime ends, and with it all exports, when the guard is dropped.
    pub fn start() -> Result<(Self, DropGuard)> {
        let failed =
            |err| Error::from(err).with_prefix("can't start the OpenTelemetry export thread");

        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(failed)?;
        let exports = Self {
            runtime: runtime.handle().clone(),
            stopped: CancellationToken::new(),
        };

        let stopped = exports.stopped.clone();
        thread::Builder::new()
            .name("otel-export".to_owned())
            .spawn(move || {
                runtime.block_on(stopped.cancelled());
                // Dropping it would wait for a DNS request.
                runtime.shutdown_background();
            })
            .map_err(failed)?;

        let guard = exports.stopped.clone().drop_guard();
        Ok((exports, guard))
    }

    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    pub fn stop(&self) {
        self.stopped.cancel();
    }

    /// Runs an export on the thread of the SDK, but with this runtime: without
    /// one, the pauses between the retries block the thread. The timeout covers
    /// everything, as in Go; the ones of the clients end with the response head
    /// or with a single try.
    pub async fn run(
        &self,
        timeout: Duration,
        export: impl Future<Output = OTelSdkResult>,
    ) -> OTelSdkResult {
        let mut limited = pin!(async {
            tokio::select! {
                biased;
                res = export => res,
                () = self.stopped.cancelled() => Err(OTelSdkError::AlreadyShutdown),
                () = tokio::time::sleep(timeout) => Err(OTelSdkError::Timeout(timeout)),
            }
        });
        std::future::poll_fn(|cx| {
            let _runtime = self.runtime.enter();
            let poll: Poll<OTelSdkResult> = limited.as_mut().poll(cx);
            poll
        })
        .await
    }
}
