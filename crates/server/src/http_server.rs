//! Port of `server/server.go`.

use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use http::header::{CONNECTION, CONTENT_TYPE, HOST};
use http::{HeaderValue, Method, Response, Version};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_responsewriter::{Aborted, HttpResponseWriter, new_response};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::conn::{ConnState, GuardedBody, RequestGuard, TimeoutStream};
use crate::middlewares::{catch_panic, panic_error};
use crate::reuseport::{self, Addr, Listener, Stream};
use crate::{AbortHandler, Context, Request, Router};

/// Max bytes in the head of a request, with the slop that Go adds.
const MAX_HEADER_BYTES: usize = (1 << 20) + 4096;

/// A running HTTP server.
pub struct Server {
    /// The actual address, e.g. with the port that the system chose.
    pub addr: Addr,
    graceful_stop_timeout: Duration,
    shutdown: CancellationToken,
    tasks: TaskTracker,
}

/// What the connections share.
struct Shared {
    router: Arc<Router>,
    http: http1::Builder,
    read_timeout: Duration,
    idle_timeout: Duration,
    shutdown: CancellationToken,
    tasks: TaskTracker,
}

/// A slot of `max_clients`. As in Go, a client that has gone keeps it until its
/// handler returns.
type Slot = Option<Arc<OwnedSemaphorePermit>>;

impl Server {
    /// Starts listening and serves in the background. Must be called in a
    /// `tokio` runtime. `cancel` is cancelled if the server fails to start and
    /// when it stops.
    pub fn start(cancel: CancellationToken, router: Arc<Router>) -> Result<Self> {
        let config = &router.config;

        let listener = reuseport::listen(config.network, &config.bind, config.socket_reuse_port)
            .and_then(|listener| Ok((listener.addr()?, listener)));
        let (addr, listener) = match listener {
            Ok(listener) => listener,
            Err(err) => {
                cancel.cancel();
                return Err(Error::new(err).with_prefix("can't start server"));
            }
        };

        let keep_alive = config.keep_alive_timeout.is_positive();
        let read_timeout = config.read_request_timeout.unsigned_abs();
        let mut http = http1::Builder::new();
        http.keep_alive(keep_alive)
            // Go sends header names in the canonical case.
            .title_case_headers(true)
            .max_buf_size(MAX_HEADER_BYTES)
            .header_read_timeout(None);

        let server = Self {
            addr,
            graceful_stop_timeout: config.graceful_stop_timeout.unsigned_abs(),
            shutdown: CancellationToken::new(),
            tasks: TaskTracker::new(),
        };

        let slots = usize::try_from(config.max_clients)
            .ok()
            .filter(|n| *n > 0)
            .map(|n| Arc::new(Semaphore::new(n.min(Semaphore::MAX_PERMITS))));
        let shared = Arc::new(Shared {
            read_timeout,
            idle_timeout: if keep_alive {
                config.keep_alive_timeout.unsigned_abs()
            } else {
                read_timeout
            },
            router,
            http,
            shutdown: server.shutdown.clone(),
            tasks: server.tasks.clone(),
        });

        server.tasks.spawn(async move {
            tracing::info!("Starting server at {}", shared.router.config.bind);

            let shutdown = shared.shutdown.clone();
            tokio::select! {
                () = shutdown.cancelled() => {}
                err = accept_loop(listener, slots, shared) => {
                    tracing::error!(source = "http_server", "{err}");
                }
            }

            cancel.cancel();
        });

        Ok(server)
    }

    /// Stops accepting connections and waits for the active requests, but no
    /// longer than the graceful stop timeout.
    pub async fn shutdown(&self) {
        tracing::info!("Shutting down the server...");

        self.shutdown.cancel();
        self.tasks.close();
        let _ = tokio::time::timeout(self.graceful_stop_timeout, self.tasks.wait()).await;
    }
}

/// Go: the caller defers `Shutdown`. A caller whose future is dropped cannot
/// run it, so a dropped server at least stops accepting connections.
impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Returns only if the listener is broken.
async fn accept_loop(
    listener: Listener,
    slots: Option<Arc<Semaphore>>,
    shared: Arc<Shared>,
) -> io::Error {
    const MAX_DELAY: Duration = Duration::from_secs(1);
    let mut delay = Duration::ZERO;

    loop {
        let slot: Slot = match &slots {
            Some(slots) => Arc::clone(slots).acquire_owned().await.ok().map(Arc::new),
            None => None,
        };

        match listener.accept().await {
            Ok((stream, remote_addr)) => {
                delay = Duration::ZERO;
                let conn = serve_connection(Arc::clone(&shared), stream, remote_addr.into(), slot);
                shared.tasks.spawn(conn);
            }
            Err(err) if is_temporary(&err) => {
                delay = (delay * 2).clamp(Duration::from_millis(5), MAX_DELAY);
                tracing::error!(
                    source = "http_server",
                    "http: Accept error: {err}; retrying in {delay:?}"
                );
                tokio::time::sleep(delay).await;
            }
            Err(err) => return err,
        }
    }
}

fn is_temporary(err: &io::Error) -> bool {
    const ENFILE: i32 = 23;
    const EMFILE: i32 = 24;

    matches!(
        err.kind(),
        io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
            | io::ErrorKind::TimedOut
    ) || matches!(err.raw_os_error(), Some(ENFILE | EMFILE))
}

async fn serve_connection(
    shared: Arc<Shared>,
    stream: Box<dyn Stream>,
    remote_addr: Arc<str>,
    slot: Slot,
) {
    let state = Arc::new(ConnState::default());
    let stream = TimeoutStream::new(
        stream,
        Arc::clone(&state),
        shared.read_timeout,
        shared.idle_timeout,
    );
    let service = service_fn(|req| {
        serve_request(
            Arc::clone(&shared),
            &state,
            req,
            Arc::clone(&remote_addr),
            slot.clone(),
        )
    });

    let mut conn = pin!(shared.http.serve_connection(TokioIo::new(stream), service));

    // An error means that the client is gone or too slow, or that the response
    // is aborted. Go does not log these.
    tokio::select! {
        _ = conn.as_mut() => {}
        () = shared.shutdown.cancelled() => {
            conn.as_mut().graceful_shutdown();
            let _ = conn.await;
        }
    }
}

/// Runs the handler in a task and returns as soon as the head of the response
/// is ready. An error cuts the connection.
fn serve_request(
    shared: Arc<Shared>,
    state: &Arc<ConnState>,
    req: http::Request<Incoming>,
    remote_addr: Arc<str>,
    slot: Slot,
) -> impl Future<Output = Result<Response<GuardedBody>, Aborted>> + use<> {
    let guard = RequestGuard::new(state);

    let disconnected = CancellationToken::new();
    let (rw, response) = new_response(
        req.method(),
        state.write_deadline.clone(),
        disconnected.clone(),
    );
    let req = req.map(drop);

    let tasks = shared.tasks.clone();
    tasks.spawn(async move {
        let _slot = slot;

        let serve = serve_http(&shared.router, rw, req, &remote_addr, disconnected);
        if let Err(payload) = catch_panic(serve).await
            && !payload.is::<AbortHandler>()
        {
            let err = panic_error(payload);
            tracing::error!(
                source = "http_server",
                "http: panic serving {remote_addr}: {err}"
            );
        }
    });

    async move {
        let (head, body) = response.await?.into_parts();
        Ok(Response::from_parts(
            head,
            GuardedBody {
                inner: body,
                _guard: guard,
            },
        ))
    }
}

/// The checks that Go's `net/http` makes before it calls the router.
async fn serve_http(
    router: &Router,
    mut rw: HttpResponseWriter,
    req: http::Request<()>,
    remote_addr: &Arc<str>,
    disconnected: CancellationToken,
) {
    if req.version() == Version::HTTP_11
        && !req.headers().contains_key(HOST)
        && req.method() != Method::CONNECT
    {
        bad_request(rw, "400 Bad Request: missing required Host header").await;
        return;
    }

    if req.method() == Method::OPTIONS && req.uri().path() == "*" {
        rw.finish().await;
        return;
    }

    match Request::new(req, Arc::clone(remote_addr), Context::new(disconnected)) {
        Some(req) => router.serve_http(rw, req).await,
        None => bad_request(rw, "400 Bad Request").await,
    }
}

async fn bad_request(mut rw: HttpResponseWriter, msg: &'static str) {
    rw.header().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    rw.header()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    rw.write_header(400);
    // The client is gone if this fails.
    let _ = rw.write(msg).await;
    rw.finish().await;
}
