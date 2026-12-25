use std::sync::Arc;

use http::Response;
use http_body_util::BodyExt;
use imgproxy_env::Env;
use imgproxy_errorreport::{self as errorreport, Reporter};
use imgproxy_monitoring::{self as monitoring, Monitoring};
use imgproxy_responsewriter::{WriteDeadline, new_response};
use imgproxy_server::{
    Config, Context, HandlerFuture, Request, ResponseWriter, Router, route_handler,
};
use tokio_util::sync::CancellationToken;

/// Runs a handler behind a router.
pub(crate) async fn serve<F>(handler: F) -> Response<String>
where
    F: for<'a> Fn(&'a str, &'a mut ResponseWriter, &'a Request) -> HandlerFuture<'a>
        + Send
        + Sync
        + 'static,
{
    let env = Env::default();
    let mut router = Router::new(
        Config::default(),
        Arc::new(Monitoring::new(&monitoring::Config::default(), 1, &env).unwrap()),
        Arc::new(Reporter::new(&errorreport::Config::default(), &env).unwrap()),
        &env,
    )
    .unwrap();
    router.get("/", route_handler(handler), &[]).silent();

    let head = http::Request::get("/").body(()).unwrap();
    let req = Request::new(head, String::new(), Context::background()).unwrap();
    let (rw, response) = new_response(
        req.method(),
        WriteDeadline::default(),
        CancellationToken::new(),
    );

    let (response, ()) = tokio::join!(
        async {
            let (head, body) = response.await.unwrap().into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            Response::from_parts(head, String::from_utf8(body.to_vec()).unwrap())
        },
        router.serve_http(rw, req)
    );
    response
}
