use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use http::{HeaderValue, Method};
use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_errorreport::Reporter;
use imgproxy_httpheaders as httpheaders;
use imgproxy_meta::KEY_REQ_ID;
use imgproxy_monitoring::Monitoring;
use imgproxy_responsewriter::{Factory, HttpResponseWriter};

use crate::errors::new_route_not_defined_error;
use crate::request::join_host_port;
use crate::{Config, Context, Error, Request, log_request, log_response, split_host_port};

pub const DEFAULT_SERVER_NAME: &str = "imgproxy";

pub type ResponseWriter = imgproxy_responsewriter::Writer;

pub type HandlerFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<(), Error>> + Send + 'a>>;

/// Handles a request: gets the request ID, the response writer and the
/// request. Make one with [`route_handler`].
pub type RouteHandler = Arc<
    dyn for<'a> Fn(&'a str, &'a mut ResponseWriter, &'a Request) -> HandlerFuture<'a> + Send + Sync,
>;

/// Wraps a handler, e.g. [`Router::with_cors`].
pub type Middleware = fn(&Router, RouteHandler) -> RouteHandler;

pub fn route_handler<F>(f: F) -> RouteHandler
where
    F: for<'a> Fn(&'a str, &'a mut ResponseWriter, &'a Request) -> HandlerFuture<'a>
        + Send
        + Sync
        + 'static,
{
    Arc::new(f)
}

pub struct Route {
    method: Method,
    path: String,
    /// The path must match as a whole, otherwise as a prefix.
    exact: bool,
    handler: RouteHandler,
    silent: bool,
}

impl Route {
    /// Turns off the request log, e.g. for `/health`.
    pub fn silent(&mut self) -> &mut Self {
        self.silent = true;
        self
    }

    fn is_match(&self, req: &Request) -> bool {
        self.method == *req.method()
            && if self.exact {
                req.path == self.path
            } else {
                req.path.starts_with(&self.path)
            }
    }
}

pub struct Router {
    rw_factory: Factory,
    pub(crate) config: Config,
    routes: Vec<Route>,
    pub(crate) monitoring: Arc<Monitoring>,
    pub(crate) error_reporter: Arc<Reporter>,
}

impl Router {
    pub fn new(
        config: Config,
        monitoring: Arc<Monitoring>,
        error_reporter: Arc<Reporter>,
        env: &Env,
    ) -> Result<Self> {
        config.validate(env)?;

        Ok(Self {
            rw_factory: Factory::new(&config.response_writer, env)?,
            config,
            routes: Vec::new(),
            monitoring,
            error_reporter,
        })
    }

    /// Adds a route. A path that ends with `*` matches as a prefix. The first
    /// middleware is the closest one to the handler.
    pub fn get(&mut self, path: &str, h: RouteHandler, middlewares: &[Middleware]) -> &mut Route {
        self.add(Method::GET, path, h, middlewares)
    }

    pub fn options(
        &mut self,
        path: &str,
        h: RouteHandler,
        middlewares: &[Middleware],
    ) -> &mut Route {
        self.add(Method::OPTIONS, path, h, middlewares)
    }

    pub fn head(&mut self, path: &str, h: RouteHandler, middlewares: &[Middleware]) -> &mut Route {
        self.add(Method::HEAD, path, h, middlewares)
    }

    /// The paths of all routes, in the order of matching.
    pub fn paths(&self) -> Vec<&str> {
        self.routes.iter().map(|r| r.path.as_str()).collect()
    }

    fn add(
        &mut self,
        method: Method,
        path: &str,
        handler: RouteHandler,
        middlewares: &[Middleware],
    ) -> &mut Route {
        let handler = middlewares.iter().fold(handler, |h, m| m(self, h));
        let (path, exact) = match path.strip_suffix('*') {
            Some(path) => (path, false),
            None => (path, true),
        };

        // Exact routes go first, otherwise the order of adding stays.
        let index = if exact {
            self.routes.partition_point(|r| r.exact)
        } else {
            self.routes.len()
        };
        self.routes.insert(
            index,
            Route {
                method,
                path: format!("{}{path}", self.config.path_prefix),
                exact,
                handler,
                silent: false,
            },
        );
        &mut self.routes[index]
    }

    /// Serves one request (Go `ServeHTTP`). A panic of the handler that is not
    /// recovered goes through and leaves the response aborted.
    pub async fn serve_http(&self, rw: HttpResponseWriter, mut req: Request) {
        let ctx = req
            .context()
            .start_request_timer(self.config.request_timeout.unsigned_abs());
        let _cancel = CancelOnDrop(ctx.clone());

        let mut rw = self.rw_factory.new_writer(rw);

        let req_id = request_id(&req);

        // Before the proxy headers replace the address: Go reports the peer.
        if self.error_reporter.is_enabled() {
            req.share_remote_addr();
        }
        let meta = ctx.meta().new_context(Some(Arc::clone(req.head())));
        meta.set(KEY_REQ_ID, req_id.clone());
        let ctx = ctx.with_meta(meta);
        req.set_context(ctx.clone());

        replace_remote_addr_from_headers(&mut req);

        rw.header().insert(
            httpheaders::SERVER,
            HeaderValue::from_static(DEFAULT_SERVER_NAME),
        );
        if let Ok(value) = HeaderValue::from_str(&req_id) {
            rw.header().insert(httpheaders::X_REQUEST_ID, value);
        }

        match self.routes.iter().find(|r| r.is_match(&req)) {
            Some(route) => {
                req.pattern.clone_from(&route.path);

                if !route.silent {
                    log_request(&req_id, &req);
                }

                // The end of the context does not stop the handler.
                let result = (route.handler)(&req_id, &mut rw, &req).await;
                // An error that gets here has nobody to handle it, as in Go.
                drop(result);
            }
            None => {
                let err = new_route_not_defined_error(&req.path);
                log_request(&req_id, &req);
                log_response(&req_id, &req, 404, Some(&err), Vec::new());
                respond_blank(&mut rw, 404).await;
            }
        }

        rw.http_response_writer().finish().await;
    }

    /// Responds with 404.
    pub fn not_found_handler() -> RouteHandler {
        route_handler(|_, rw, _| {
            Box::pin(async {
                respond_blank(rw, 404).await;
                Ok(())
            })
        })
    }

    /// Responds with 200.
    pub fn ok_handler() -> RouteHandler {
        route_handler(|_, rw, _| {
            Box::pin(async {
                respond_blank(rw, 200).await;
                Ok(())
            })
        })
    }
}

async fn respond_blank(rw: &mut ResponseWriter, status: u16) {
    rw.header().insert(
        httpheaders::CONTENT_TYPE,
        HeaderValue::from_static("text/plain"),
    );
    rw.write_header(status);
    // A single byte makes AWS Lambda happy.
    let _ = rw.write(" ").await;
}

fn is_valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The request ID from the headers or from the AWS Lambda context, or a new one.
fn request_id(req: &Request) -> String {
    let id = req.header(httpheaders::X_REQUEST_ID);
    if is_valid_request_id(id) {
        return id.to_owned();
    }

    lambda_request_id(req.header(httpheaders::X_AMZN_REQUEST_CONTEXT_HEADER))
        .filter(|id| is_valid_request_id(id))
        .unwrap_or_else(|| nanoid::nanoid!())
}

fn lambda_request_id(context: &str) -> Option<String> {
    let context: serde_json::Value = serde_json::from_str(context).ok()?;
    // Go matches JSON keys without regard to case.
    let (_, id) = context
        .as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("requestId"))?;
    id.as_str().map(str::to_owned)
}

fn replace_remote_addr_from_headers(req: &mut Request) {
    let forwarded_for = req.header(httpheaders::X_FORWARDED_FOR);
    let first_forwarded = match forwarded_for.find(',') {
        Some(index) if index > 0 => &forwarded_for[..index],
        _ => forwarded_for,
    };

    let ip = [
        req.header(httpheaders::CF_CONNECTING_IP),
        first_forwarded,
        req.header(httpheaders::X_REAL_IP),
    ]
    .into_iter()
    .find(|ip| !ip.is_empty());

    if let Some(ip) = ip {
        let port = split_host_port(&req.remote_addr).map_or("80", |(_, port)| port);
        req.remote_addr = join_host_port(ip.trim(), port).into();
    }
}

/// Go `defer timeoutCancel()`.
struct CancelOnDrop(Context);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
