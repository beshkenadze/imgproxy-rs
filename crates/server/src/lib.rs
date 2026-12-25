//! Port of the Go `server` package on top of `hyper`.
//!
//! A handler has the shape of the Go `RouteHandler`: it gets the request ID,
//! the response writer and the request, writes the response by itself, and
//! returns an [`Error`] that [`Router::with_report_error`] turns into an error
//! page. Every handler runs in a task of its own, and `write` waits for the
//! client.
//!
//! ```
//! use imgproxy_server::{ResponseWriter, Request, Error, Router, abort_handler, route_handler};
//!
//! async fn hello(_req_id: &str, rw: &mut ResponseWriter, req: &Request) -> Result<(), Error> {
//!     // Before the first byte: return an error to send an error page.
//!     if let Some(err) = req.context().check_timeout() {
//!         return Err(Error::new(err, "timeout"));
//!     }
//!
//!     rw.set_content_type("text/plain");
//!     rw.write_header(200);
//!
//!     for part in ["hello ", "world"] {
//!         // After the first byte: cut the connection.
//!         if rw.write(part).await.is_err() {
//!             abort_handler();
//!         }
//!     }
//!     Ok(())
//! }
//!
//! fn routes(r: &mut Router) {
//!     r.get(
//!         "/*",
//!         route_handler(|req_id, rw, req| Box::pin(hello(req_id, rw, req))),
//!         &[Router::with_panic, Router::with_report_error],
//!     );
//! }
//! ```

mod config;
mod conn;
mod context;
mod error_page;
mod errors;
mod http_server;
mod logging;
mod middlewares;
mod request;
pub mod reuseport;
mod router;
#[cfg(test)]
mod tests;

pub use config::Config;
pub use context::{Context, ContextError, is_canceled, is_deadline_exceeded};
pub use errors::{
    Error, InvalidSecretError, RequestCancelledError, RequestTimeoutError, RouteNotDefinedError,
};
pub use http_server::Server;
pub use logging::{log_request, log_response};
pub use middlewares::{AbortHandler, abort_handler};
pub use request::{Request, split_host_port};
pub use router::{
    DEFAULT_SERVER_NAME, HandlerFuture, Middleware, ResponseWriter, Route, RouteHandler, Router,
    route_handler,
};
