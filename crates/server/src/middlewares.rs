use std::any::Any;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;

use http::HeaderValue;
use imgproxy_base::errctx;
use imgproxy_httpheaders as httpheaders;
use subtle::ConstantTimeEq;

use crate::errors::{ERR_CATEGORY_SECURITY, ERR_CATEGORY_UNEXPECTED, new_invalid_secret_error};
use crate::{Error, RouteHandler, Router, error_page, is_canceled, log_response, route_handler};

/// The panic payload that cuts the connection without a log line (Go
/// `http.ErrAbortHandler`).
#[derive(Debug)]
pub struct AbortHandler;

/// Stops the handler and cuts the connection (Go `panic(http.ErrAbortHandler)`).
/// Use it when the response cannot be completed after its start.
pub fn abort_handler() -> ! {
    // Unlike `panic_any`, this does not call the panic hook.
    resume_unwind(Box::new(AbortHandler))
}

impl Router {
    /// Starts and ends the request in the monitoring.
    pub fn with_monitoring(&self, h: RouteHandler) -> RouteHandler {
        if !self.monitoring.enabled() {
            return h;
        }

        let monitoring = Arc::clone(&self.monitoring);
        route_handler(move |req_id, rw, req| {
            let h = Arc::clone(&h);
            let (meta, span) = monitoring.start_request(
                req.context().meta(),
                rw,
                req.head(),
                &req.request_uri,
                &req.remote_addr,
            );
            let mut req = req.clone();
            req.set_context(req.context().with_meta(meta));

            Box::pin(async move {
                let _span = span;
                h(req_id, rw, &req).await
            })
        })
    }

    pub fn with_cors(&self, h: RouteHandler) -> RouteHandler {
        if self.config.cors_allow_origin.is_empty() {
            return h;
        }

        let Ok(allow_origin) = HeaderValue::from_bytes(self.config.cors_allow_origin.as_bytes())
        else {
            tracing::error!("The allowed CORS origin is not a valid header value");
            return h;
        };

        route_handler(move |req_id, rw, req| {
            rw.header().insert(
                httpheaders::ACCESS_CONTROL_ALLOW_ORIGIN,
                allow_origin.clone(),
            );
            rw.header().insert(
                httpheaders::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, OPTIONS"),
            );

            h(req_id, rw, req)
        })
    }

    /// Checks the `Authorization` header.
    pub fn with_secret(&self, h: RouteHandler) -> RouteHandler {
        if self.config.secret.is_empty() {
            return h;
        }

        let auth_header = format!("Bearer {}", self.config.secret).into_bytes();

        route_handler(move |req_id, rw, req| {
            let value = req
                .headers()
                .get(httpheaders::AUTHORIZATION)
                .map_or(&b""[..], HeaderValue::as_bytes);

            if value.ct_eq(&auth_header).into() {
                h(req_id, rw, req)
            } else {
                Box::pin(async {
                    Err(Error::new(
                        new_invalid_secret_error(),
                        ERR_CATEGORY_SECURITY,
                    ))
                })
            }
        })
    }

    /// Converts a panic to an error, except for [`AbortHandler`].
    pub fn with_panic(&self, h: RouteHandler) -> RouteHandler {
        route_handler(move |req_id, rw, req| {
            let h = Arc::clone(&h);

            Box::pin(async move {
                let payload = match catch_panic(async { h(req_id, rw, req).await }).await {
                    Ok(result) => return result,
                    Err(payload) => payload,
                };

                if payload.is::<AbortHandler>() {
                    resume_unwind(payload);
                }

                Err(Error::new(panic_error(payload), ERR_CATEGORY_UNEXPECTED))
            })
        })
    }

    /// Reports and logs the error of the handler and responds with it. It
    /// should be placed after `with_monitoring`, but before `with_panic`.
    ///
    /// If the handler has already started the response, the message is added to
    /// the body, as in Go.
    pub fn with_report_error(&self, h: RouteHandler) -> RouteHandler {
        let monitoring = Arc::clone(&self.monitoring);
        let error_reporter = Arc::clone(&self.error_reporter);
        let development_errors_mode = self.config.development_errors_mode;

        route_handler(move |req_id, rw, req| {
            let h = Arc::clone(&h);
            let monitoring = Arc::clone(&monitoring);
            let error_reporter = Arc::clone(&error_reporter);

            Box::pin(async move {
                let Err(Error { err, category }) = h(req_id, rw, req).await else {
                    return Ok(());
                };

                let meta = req.context().meta();

                if !is_canceled(&err) {
                    monitoring.send_error(meta, category, &err);
                }

                if err.should_report() {
                    error_reporter.report(meta, &err);
                }

                log_response(req_id, req, err.status_code(), Some(&err), Vec::new());

                let (body, content_type) = if development_errors_mode {
                    error_page::generate(&err, req_id, req)
                } else {
                    (err.public_message().to_owned(), "text/plain")
                };

                rw.header().insert(
                    httpheaders::CONTENT_TYPE,
                    HeaderValue::from_static(content_type),
                );
                rw.write_header(err.status_code());
                // Go ignores the result, too: the client is gone.
                let _ = rw.write(body).await;

                Ok(())
            })
        })
    }
}

pub(crate) async fn catch_panic<F: Future>(fut: F) -> Result<F::Output, Box<dyn Any + Send>> {
    let mut fut = pin!(fut);

    std::future::poll_fn(move |cx| {
        // The future is not polled again after a panic.
        match catch_unwind(AssertUnwindSafe(|| fut.as_mut().poll(cx))) {
            Ok(poll) => poll.map(Ok),
            Err(payload) => Poll::Ready(Err(payload)),
        }
    })
    .await
}

/// The error that `payload` carries, or one with the panic message.
pub(crate) fn panic_error(payload: Box<dyn Any + Send>) -> errctx::Error {
    let payload = match payload.downcast::<errctx::Error>() {
        Ok(err) => return *err,
        Err(payload) => payload,
    };

    let msg = if let Some(msg) = payload.downcast_ref::<&str>() {
        msg
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg
    } else {
        "unknown payload"
    };
    errctx::Error::text(format!("panic: {msg}"))
}
