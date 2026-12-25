//! Port of the `server/*_test.go` files that need a router.

use std::panic::panic_any;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::{HeaderValue, Method, Response};
use http_body_util::BodyExt;
use imgproxy_base::errctx;
use imgproxy_env::Env;
use imgproxy_errorreport::{self as errorreport, Reporter, TestReporter};
use imgproxy_httpheaders as httpheaders;
use imgproxy_monitoring::Monitoring;
use imgproxy_responsewriter::{Aborted, Factory, WriteDeadline, new_response};
use tokio_util::sync::CancellationToken;

use crate::middlewares::catch_panic;
use crate::*;

fn new_router(config: Config) -> Router {
    let monitoring = Monitoring::without_backends(1);
    let reporter = Reporter::new(&errorreport::Config::default(), &Env::default()).unwrap();
    Router::new(
        config,
        Arc::new(monitoring),
        Arc::new(reporter),
        &Env::default(),
    )
    .unwrap()
}

fn api_router() -> Router {
    new_router(Config {
        path_prefix: "/api".to_owned(),
        ..Config::default()
    })
}

fn request(method: Method, uri: &str, headers: &[(&'static str, &str)]) -> Request {
    let mut head = http::Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        head = head.header(*name, *value);
    }
    let head = head.body(()).unwrap();
    Request::new(head, "original:8080".to_owned(), Context::background()).unwrap()
}

/// `Err` if the handler did not finish the response.
async fn serve(router: &Router, req: Request) -> Result<Response<String>, Aborted> {
    let (rw, response) = new_response(
        req.method(),
        WriteDeadline::default(),
        CancellationToken::new(),
    );
    let _ = catch_panic(router.serve_http(rw, req)).await;

    let (head, body) = response.await?.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    Ok(Response::from_parts(head, body))
}

async fn get(router: &Router, uri: &str, headers: &[(&'static str, &str)]) -> Response<String> {
    serve(router, request(Method::GET, uri, headers))
        .await
        .unwrap()
}

/// A handler that writes `body` and keeps the request that it got.
fn capture(body: &'static str, seen: &Arc<Mutex<Option<Request>>>) -> RouteHandler {
    let seen = Arc::clone(seen);
    route_handler(move |_, rw, req| {
        *seen.lock().unwrap() = Some(req.clone());
        Box::pin(async move {
            rw.write_header(200);
            rw.write(body).await.unwrap();
            Ok(())
        })
    })
}

fn noop() -> RouteHandler {
    route_handler(|_, _, _| Box::pin(async { Ok(()) }))
}

#[tokio::test]
async fn http_methods() {
    let seen = Arc::default();
    let mut router = api_router();
    router.get("/get-test", capture("GET response", &seen), &[]);
    router.options("/options-test*", capture("OPTIONS response", &seen), &[]);
    router.head("/head-test", capture("", &seen), &[]);

    for (method, path, body, pattern) in [
        (
            Method::GET,
            "/api/get-test",
            "GET response",
            "/api/get-test",
        ),
        (
            Method::OPTIONS,
            "/api/options-test",
            "OPTIONS response",
            "/api/options-test",
        ),
        (
            Method::OPTIONS,
            "/api/options-test/sub",
            "OPTIONS response",
            "/api/options-test",
        ),
        (Method::HEAD, "/api/head-test", "", "/api/head-test"),
    ] {
        let response = serve(&router, request(method.clone(), path, &[]))
            .await
            .unwrap();
        assert_eq!(response.body(), body);

        let seen = seen.lock().unwrap().take().unwrap();
        assert_eq!(*seen.method(), method);
        assert_eq!(seen.path, path);
        assert_eq!(seen.pattern, pattern);
    }

    let response = serve(&router, request(Method::POST, "/api/get-test", &[]))
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn middleware_order() {
    static ORDER: Mutex<Vec<&str>> = Mutex::new(Vec::new());

    fn traced(name: &'static str, next: RouteHandler) -> RouteHandler {
        route_handler(move |req_id, rw, req| {
            ORDER.lock().unwrap().push(name);
            next(req_id, rw, req)
        })
    }

    let mut router = api_router();
    router.get(
        "/test",
        traced("handler", noop()),
        &[
            |_, next| traced("middleware2", next),
            |_, next| traced("middleware1", next),
        ],
    );
    get(&router, "/api/test", &[]).await;

    assert_eq!(
        *ORDER.lock().unwrap(),
        ["middleware1", "middleware2", "handler"]
    );
}

#[tokio::test]
async fn serve_http() {
    let mut router = api_router();
    router.get(
        "/test",
        route_handler(|_, rw, _| {
            Box::pin(async {
                rw.header()
                    .insert("Custom-Header", HeaderValue::from_static("test-value"));
                rw.write_header(200);
                rw.write("success").await.unwrap();
                Ok(())
            })
        }),
        &[],
    );
    let response = get(&router, "/api/test", &[]).await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), "success");
    assert_eq!(response.headers()["Custom-Header"], "test-value");
    assert_eq!(response.headers()[httpheaders::SERVER], DEFAULT_SERVER_NAME);
    assert!(!response.headers()[httpheaders::X_REQUEST_ID].is_empty());
}

#[tokio::test]
async fn request_id() {
    let mut router = api_router();
    router.get("/test", noop(), &[]);

    let id = async |headers: &[(&'static str, &str)]| {
        let response = get(&router, "/api/test", headers).await;
        let id = &response.headers()[httpheaders::X_REQUEST_ID];
        id.to_str().unwrap().to_owned()
    };
    let is_generated = |id: &str| {
        id.len() == 21
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };

    assert_eq!(
        id(&[(httpheaders::X_REQUEST_ID, "valid-id-123")]).await,
        "valid-id-123"
    );
    assert!(is_generated(
        &id(&[(httpheaders::X_REQUEST_ID, "invalid id with spaces!")]).await
    ));
    assert!(is_generated(&id(&[]).await));

    let lambda = httpheaders::X_AMZN_REQUEST_CONTEXT_HEADER;
    assert_eq!(
        id(&[(lambda, r#"{"requestId":"lambda-req-123"}"#)]).await,
        "lambda-req-123"
    );
    assert!(is_generated(&id(&[(lambda, r#"{"requestId":1}"#)]).await));
}

#[tokio::test]
async fn replace_ip() {
    let seen = Arc::default();
    let mut router = api_router();
    router.get("/test", capture("", &seen), &[]);

    for (header, value, expected) in [
        (httpheaders::CF_CONNECTING_IP, "1.2.3.4", "1.2.3.4:8080"),
        (
            httpheaders::X_FORWARDED_FOR,
            "5.6.7.8, 9.10.11.12",
            "5.6.7.8:8080",
        ),
        (
            httpheaders::X_FORWARDED_FOR,
            "13.14.15.16",
            "13.14.15.16:8080",
        ),
        (httpheaders::X_REAL_IP, "17.18.19.20", "17.18.19.20:8080"),
        (httpheaders::X_REAL_IP, "::1", "[::1]:8080"),
    ] {
        get(&router, "/api/test", &[(header, value)]).await;
        let seen = seen.lock().unwrap().take().unwrap();
        assert_eq!(&*seen.remote_addr, expected);
    }
}

#[test]
fn route_order() {
    let mut router = api_router();
    router.get("/test*", noop(), &[]);
    router.get("/test/path", noop(), &[]);
    router.get("/test/path/nested", noop(), &[]);

    assert_eq!(
        router.paths(),
        ["/api/test/path", "/api/test/path/nested", "/api/test"]
    );
}

#[tokio::test]
async fn request_metadata() {
    let seen = Arc::default();
    let mut router = new_router(Config::default());
    router.get("/*", capture("", &seen), &[]);
    get(&router, "/a", &[(httpheaders::X_REQUEST_ID, "id")]).await;

    let seen = seen.lock().unwrap().take().unwrap();
    let meta = seen.context().meta();
    assert_eq!(
        meta.get::<String>(imgproxy_meta::KEY_REQ_ID).as_deref(),
        Some("id")
    );
    assert_eq!(meta.request().unwrap().uri(), "/a");
    // The request is over.
    assert_eq!(seen.context().err(), Some(ContextError::Canceled));
}

#[tokio::test]
async fn reporters_get_the_address_of_the_peer() {
    let (reporter, _) = Reporter::new_test();
    let disabled = new_router(Config::default()).error_reporter;

    for (reporter, expected) in [(Arc::new(reporter), Some("@")), (disabled, None)] {
        let seen = Arc::default();
        let mut router = new_router(Config::default());
        router.error_reporter = reporter;
        router.get("/*", capture("", &seen), &[]);

        let mut req = request(Method::GET, "/a", &[(httpheaders::X_REAL_IP, "1.2.3.4")]);
        req.remote_addr = "@".into();
        serve(&router, req).await.unwrap();

        let seen = seen.lock().unwrap().take().unwrap();
        assert_eq!(&*seen.remote_addr, "1.2.3.4:80");
        let head = seen.context().meta().request().unwrap();
        let addr = head.extensions().get::<errorreport::RemoteAddr>();
        assert_eq!(addr.map(|addr| &*addr.0), expected);
    }
}

#[tokio::test]
async fn with_cors() {
    for (origin, expected_origin, expected_methods) in [
        (
            "https://example.com",
            Some("https://example.com"),
            Some("GET, OPTIONS"),
        ),
        ("", None, None),
    ] {
        let mut router = new_router(Config {
            cors_allow_origin: origin.to_owned(),
            ..Config::default()
        });
        router.get("/test", noop(), &[Router::with_cors]);
        let response = get(&router, "/test", &[]).await;

        let header = |name| response.headers().get(name).map(|v| v.to_str().unwrap());
        assert_eq!(
            header(httpheaders::ACCESS_CONTROL_ALLOW_ORIGIN),
            expected_origin
        );
        assert_eq!(
            header(httpheaders::ACCESS_CONTROL_ALLOW_METHODS),
            expected_methods
        );
    }
}

#[tokio::test]
async fn with_secret() {
    for (secret, auth_header, expected) in [
        ("test-secret", "Bearer test-secret", 200),
        ("foo-secret", "Bearer wrong-secret", 403),
        ("foo-secret", "", 403),
        ("", "", 200),
    ] {
        let mut router = new_router(Config {
            secret: secret.to_owned(),
            ..Config::default()
        });
        router.get(
            "/test",
            noop(),
            &[Router::with_secret, Router::with_report_error],
        );
        let response = get(
            &router,
            "/test",
            &[(httpheaders::AUTHORIZATION, auth_header)],
        )
        .await;

        assert_eq!(response.status(), expected);
    }
}

fn reporting_router(config: Config) -> (Router, TestReporter) {
    let monitoring = Monitoring::without_backends(1);
    let (reporter, test_reporter) = Reporter::new_test();
    let router = Router::new(
        config,
        Arc::new(monitoring),
        Arc::new(reporter),
        &Env::default(),
    )
    .unwrap();
    (router, test_reporter)
}

#[tokio::test]
async fn into_with_error() {
    let (mut router, reporter) = reporting_router(Config::default());
    router.get(
        "/test",
        route_handler(|_, _, _| {
            Box::pin(async {
                Err(Error::new(
                    errctx::Error::text("test error"),
                    "test-category",
                ))
            })
        }),
        &[Router::with_report_error],
    );
    let response = get(&router, "/test", &[]).await;

    assert_eq!(response.status(), 500);
    assert_eq!(response.headers()[httpheaders::CONTENT_TYPE], "text/plain");
    assert_eq!(response.body(), "Internal error");
    assert_eq!(reporter.reports()[0].err.to_string(), "test error");
}

#[tokio::test]
async fn development_errors_mode() {
    let (mut router, _) = reporting_router(Config {
        development_errors_mode: true,
        ..Config::default()
    });
    router.get(
        "/test",
        route_handler(|_, _, _| {
            Box::pin(async { Err(Error::new(errctx::Error::text("test <error>"), "test")) })
        }),
        &[Router::with_report_error],
    );

    let response = get(&router, "/test", &[(httpheaders::ACCEPT, "text/html")]).await;
    assert!(response.body().contains("test &lt;error&gt;"));
    let response = get(&router, "/test", &[]).await;
    assert!(response.body().starts_with("test <error>\n\n"));
}

#[tokio::test]
async fn into_error_after_headers() {
    let (mut router, reporter) = reporting_router(Config::default());
    router.get(
        "/test",
        route_handler(|_, rw, _| {
            Box::pin(async {
                rw.set_content_type("image/png");
                rw.write_header(200);
                rw.write("data").await.unwrap();
                Err(Error::new(errctx::Error::text("late"), "io"))
            })
        }),
        &[Router::with_report_error],
    );
    let response = get(&router, "/test", &[]).await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()[httpheaders::CONTENT_TYPE], "image/png");
    assert_eq!(response.body(), "dataInternal error");
    assert!(reporter.called());
}

#[tokio::test]
async fn into_panic() {
    fn payload_handler(panic: fn() -> !) -> RouteHandler {
        route_handler(move |_, _, _| Box::pin(async move { panic() }))
    }

    for (panic, status, message) in [
        (
            (|| panic!("string panic")) as fn() -> !,
            500,
            "panic: string panic",
        ),
        (
            || panic!("formatted {}", std::hint::black_box(1)),
            500,
            "panic: formatted 1",
        ),
        (
            || panic_any(errctx::Error::text("panic error").with_status_code(422)),
            422,
            "panic error",
        ),
        (|| panic_any(1_u8), 500, "panic: unknown payload"),
    ] {
        let (mut router, reporter) = reporting_router(Config::default());
        router.get(
            "/test",
            payload_handler(panic),
            &[Router::with_panic, Router::with_report_error],
        );
        let response = get(&router, "/test", &[]).await;

        assert_eq!(response.status(), status);
        assert_eq!(reporter.reports()[0].err.to_string(), message);
    }
}

#[tokio::test]
async fn into_panic_in_the_handler_itself() {
    let mut router = new_router(Config::default());
    router.get(
        "/test",
        route_handler(|_, _, _| panic!("before the future")),
        &[Router::with_panic, Router::with_report_error],
    );

    assert_eq!(get(&router, "/test", &[]).await.status(), 500);
}

#[tokio::test]
async fn into_panic_with_abort_handler() {
    let (mut router, reporter) = reporting_router(Config::default());
    router.get(
        "/test",
        route_handler(|_, _, _| Box::pin(async { abort_handler() })),
        &[Router::with_panic, Router::with_report_error],
    );

    assert!(
        serve(&router, request(Method::GET, "/test", &[]))
            .await
            .is_err()
    );
    assert!(!reporter.called());
}

#[tokio::test]
async fn into_panic_with_non_error_preserves_value() {
    let router = new_router(Config::default());
    let handler = router.with_panic(route_handler(|_, _, _| {
        Box::pin(async { panic!("string panic") })
    }));

    let (rw, _response) = new_response(
        &Method::GET,
        WriteDeadline::default(),
        CancellationToken::new(),
    );
    let mut rw = Factory::new(&Default::default(), &Env::default())
        .unwrap()
        .new_writer(rw);
    let req = request(Method::GET, "/test", &[]);

    let err = handler("req-id", &mut rw, &req).await.unwrap_err();
    assert!(err.err.to_string().contains("string panic"));
    assert_eq!(err.category, "unexpected");
}

#[tokio::test]
async fn request_timeout_cancels_the_context_only() {
    let (mut router, reporter) = reporting_router(Config {
        request_timeout: time::Duration::milliseconds(20),
        ..Config::default()
    });
    router.get(
        "/test",
        route_handler(|_, _, req| {
            Box::pin(async {
                req.context().cancelled().await;
                let err = req.context().check_timeout().unwrap();
                Err(Error::new(err, "processing"))
            })
        }),
        &[Router::with_report_error],
    );
    let response = get(&router, "/test", &[]).await;

    assert_eq!(response.status(), 503);
    assert_eq!(response.body(), "Timeout");
    assert!(!reporter.called());
}

#[test]
fn check_timeout() {
    let start = |timeout| Context::background().start_request_timer(timeout);

    assert!(Context::background().check_timeout().is_none());
    assert!(start(Duration::from_secs(10)).check_timeout().is_none());

    let ctx = start(Duration::from_secs(10));
    ctx.cancel();
    let err = ctx.check_timeout().unwrap();
    assert_eq!(err.status_code(), 499);
    assert!(err.is::<RequestCancelledError>());

    let ctx = start(Duration::from_nanos(1));
    std::thread::sleep(Duration::from_millis(10));
    let err = ctx.check_timeout().unwrap();
    assert_eq!(err.status_code(), 503);
    assert!(err.is::<RequestTimeoutError>());
    assert!(ctx.token().is_cancelled());
    // The first cause stays.
    ctx.cancel();
    assert_eq!(ctx.err(), Some(ContextError::DeadlineExceeded));
}

#[tokio::test]
async fn deadline_wakes_waiters() {
    let ctx = Context::background().start_request_timer(Duration::from_millis(10));

    tokio::time::timeout(Duration::from_secs(5), ctx.cancelled())
        .await
        .expect("the deadline must end the context");

    assert_eq!(ctx.err(), Some(ContextError::DeadlineExceeded));
    assert!(ctx.token().is_cancelled());
}

#[test]
fn socket_file_is_removed_unless_abstract() {
    use crate::reuseport::SocketFile;

    let dir = std::env::temp_dir().join(format!("imgproxy-socket-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let plain = dir.join("plain.sock");
    std::fs::write(&plain, b"").unwrap();
    drop(SocketFile::new(plain.to_str().unwrap()));
    assert!(!plain.exists());

    // A relative name, as the address of an abstract socket is.
    let name = format!("@imgproxy-socket-file-{}", std::process::id());
    std::fs::write(&name, b"").unwrap();
    drop(SocketFile::new(&name));
    let kept = std::path::Path::new(&name).exists();
    std::fs::remove_file(&name).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(kept);
}

#[test]
fn error_category() {
    let category = |err: errctx::Error| Error::new(err, "test").category;
    let ctx = Context::background();
    ctx.cancel();

    assert_eq!(category(errctx::Error::text("boom")), "test");
    assert_eq!(category(ctx.check_timeout().unwrap()), "timeout");
    assert_eq!(category(ContextError::DeadlineExceeded.into()), "timeout");
    assert_eq!(
        category(std::io::Error::other(ContextError::Canceled).into()),
        "timeout"
    );
}

/// The middleware costs nothing when no backend is enabled.
#[test]
fn with_monitoring_without_backends() {
    let handler = route_handler(|_, _, _| Box::pin(async { Ok(()) }));
    let wrapped = new_router(Config::default()).with_monitoring(Arc::clone(&handler));
    assert!(Arc::ptr_eq(&handler, &wrapped));
}

#[test]
fn load_config_from_env_graceful_stop_timeout() {
    for (vars, expected) in [
        (vec![], 20),
        (vec![("IMGPROXY_TIMEOUT", "30")], 60),
        (
            vec![
                ("IMGPROXY_TIMEOUT", "30"),
                ("IMGPROXY_GRACEFUL_STOP_TIMEOUT", "5"),
            ],
            5,
        ),
        (vec![("IMGPROXY_GRACEFUL_STOP_TIMEOUT", "5")], 5),
    ] {
        let c = Config::load_from_env(&Env::from_pairs(vars)).unwrap();
        assert_eq!(c.graceful_stop_timeout, time::Duration::seconds(expected));
    }
}

#[test]
fn load_config_from_env_bind() {
    let load = |vars: &[(&str, &str)]| {
        Config::load_from_env(&Env::from_pairs(vars.iter().copied())).unwrap()
    };

    assert_eq!(load(&[]).bind, ":8080");
    assert_eq!(load(&[("PORT", "1234")]).bind, ":1234");
    let c = load(&[
        ("PORT", "1234"),
        ("IMGPROXY_BIND", "127.0.0.1:80"),
        ("IMGPROXY_NETWORK", "TCP4"),
        ("IMGPROXY_TTL", "7"),
    ]);
    assert_eq!(c.bind, "127.0.0.1:80");
    assert_eq!(c.network, "tcp4");
    assert_eq!(c.response_writer.default_ttl, 7);
}
