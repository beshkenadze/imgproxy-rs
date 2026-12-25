//! The cloud storages through the real transport and its environment variables.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Request as HttpRequest, Response};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_fetcher_transport::{
    Body, Config, Context, ContextError, Request, RoundTripper, Transport, Url, escape_url,
};
use imgproxy_storage_testsuite::{Server, require_denied_container_bypass_blocked, response};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SCHEMES: [&str; 4] = ["s3", "gs", "abs", "swift"];

/// The variables that turn on the storage of the scheme.
fn storage_env(scheme: &str, url: &str) -> Env {
    let auth_url = format!("{url}/v1");
    let vars: &[(&str, &str)] = match scheme {
        "s3" => &[
            ("IMGPROXY_USE_S3", "true"),
            ("IMGPROXY_S3_ENDPOINT", url),
            ("IMGPROXY_S3_ENDPOINT_USE_PATH_STYLE", "true"),
            ("AWS_ACCESS_KEY_ID", "key"),
            ("AWS_SECRET_ACCESS_KEY", "secret"),
        ],
        "gs" => &[("IMGPROXY_USE_GCS", "true"), ("IMGPROXY_GCS_ENDPOINT", url)],
        "abs" => &[
            ("IMGPROXY_USE_ABS", "true"),
            ("IMGPROXY_ABS_NAME", "account"),
            ("IMGPROXY_ABS_KEY", "dGVzdGtleQ=="),
            ("IMGPROXY_ABS_ENDPOINT", url),
        ],
        "swift" => &[
            ("IMGPROXY_USE_SWIFT", "true"),
            ("IMGPROXY_SWIFT_USERNAME", "user"),
            ("IMGPROXY_SWIFT_API_KEY", "key"),
            ("IMGPROXY_SWIFT_AUTH_URL", &auth_url),
        ],
        _ => unreachable!(),
    };

    let mut env = Env::from_pairs([
        ("AWS_CONFIG_FILE", "/nonexistent/config"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent/credentials"),
    ]);
    for (name, value) in vars {
        env.insert(*name, *value);
    }
    env
}

async fn new_transport(env: &Env) -> Arc<Transport> {
    let mut config = Config::load_from_env(env).unwrap();
    config.gcs.test_no_auth = true;
    Arc::new(Transport::new(&config, env).await.unwrap())
}

async fn get(transport: &Transport, ctx: &Context, url: &str) -> Result<Response<Body>> {
    transport
        .round_trip(&Request {
            ctx: ctx.clone(),
            url: Url::parse(&escape_url(url)).unwrap(),
            headers: HeaderMap::new(),
        })
        .await
}

/// Any object of any storage, and the login of Swift.
fn fake_storage(req: &HttpRequest<Bytes>) -> Response<Bytes> {
    let host = req.headers()["host"].to_str().unwrap();
    let mut res = response(200, "data");
    for (name, value) in [
        ("x-storage-url", format!("http://{host}/storage")),
        ("x-auth-token", "TOKEN".to_owned()),
    ] {
        res.headers_mut().insert(name, value.parse().unwrap());
    }
    res
}

#[tokio::test]
async fn variables_register_the_storages() {
    let server = Server::start(fake_storage).await;

    for scheme in SCHEMES {
        let transport = new_transport(&storage_env(scheme, server.url())).await;
        for other in SCHEMES {
            assert_eq!(transport.is_protocol_registered(other), other == scheme);
        }

        let url = format!("{scheme}://bucket/dir/object");
        let res = get(&transport, &Context::default(), &url).await.unwrap();
        assert_eq!(res.status(), 200, "{scheme}");
        let mut data = Vec::new();
        res.into_body().read_to_end(&mut data).await.unwrap();
        assert_eq!(data, b"data", "{scheme}");
    }
}

fn denied_env(scheme: &str, url: &str, denied: &[String]) -> Env {
    let name = match scheme {
        "s3" => "IMGPROXY_S3_DENIED_BUCKETS",
        "gs" => "IMGPROXY_GCS_DENIED_BUCKETS",
        "abs" => "IMGPROXY_ABS_DENIED_BUCKETS",
        _ => "IMGPROXY_SWIFT_DENIED_BUCKETS",
    };
    let mut env = storage_env(scheme, url);
    env.insert(name, denied.join(","));
    env
}

#[tokio::test]
async fn denied_container_bypass() {
    for scheme in SCHEMES {
        let server = Server::start(fake_storage).await;

        require_denied_container_bypass_blocked(
            &server,
            "denied",
            "object",
            async |denied| new_transport(&denied_env(scheme, server.url(), &denied)).await,
            async |transport, url| {
                let url = url.replacen("test", scheme, 1);
                let _ = get(&transport, &Context::default(), &url).await;
            },
        )
        .await;
    }
}

#[tokio::test]
async fn dot_segments_do_not_reach_a_denied_container() {
    let denied = ["denied".to_owned()];

    for scheme in SCHEMES {
        let server = Server::start(fake_storage).await;
        let transport = new_transport(&denied_env(scheme, server.url(), &denied)).await;
        server.take_requests();

        for path in [
            "../denied/object",
            "./denied/object",
            "allowed/.",
            "allowed/..",
        ] {
            let url = format!("{scheme}://{path}");
            let _ = get(&transport, &Context::default(), &url).await;
            assert!(server.take_requests().is_empty(), "{url}");
        }

        for key in [
            "../denied/object",
            "a/../../denied/object",
            "./object",
            "a/..",
        ] {
            let url = format!("{scheme}://allowed/{key}");
            let _ = get(&transport, &Context::default(), &url).await;
            let requests = server.take_requests();
            let paths: Vec<_> = requests.iter().map(|req| req.uri().path()).collect();
            if matches!(scheme, "gs" | "abs") {
                // The escaped slashes keep the key in one segment.
                let sent = format!("/allowed/{}", key.replace('/', "%2F"));
                assert_eq!(paths.len(), 1, "{url}");
                assert!(paths[0].ends_with(&sent), "{url}: {paths:?}");
            } else {
                assert!(paths.is_empty(), "{url}: {paths:?}");
            }
        }

        // Percent signs of the key, which the HTTP client must not decode.
        for segment in ["%2e%2e", ".%2e", "%2E.", "%252e%252e"] {
            let url = format!("{scheme}://allowed/{segment}/denied/object");
            let _ = get(&transport, &Context::default(), &url).await;
            let requests = server.take_requests();
            let path = requests[0].uri().path();
            assert!(path.contains("/allowed/"), "{url}: {path}");
        }
    }
}

/// The storage sends a part of the object and nothing more.
#[tokio::test]
async fn stalled_body_ends_with_the_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nX-Auth-Token: T\r\nX-Storage-Url: {url}\r\n\r\n"
    );
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut conn, _)) = listener.accept().await {
            let _ = conn.read(&mut [0; 4096]).await;
            let _ = conn.write_all(format!("{head}012").as_bytes()).await;
            open.push(conn);
        }
    });

    for scheme in SCHEMES {
        let transport = new_transport(&storage_env(scheme, &url)).await;
        let ctx = Context::default().with_timeout(Duration::from_secs(60));
        let url = format!("{scheme}://bucket/object");
        let mut body = get(&transport, &ctx, &url).await.unwrap().into_body();

        let mut data = [0; 3];
        body.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"012");

        ctx.cancel();
        let read = tokio::time::timeout(Duration::from_secs(5), body.read(&mut data));
        let err = read.await.expect(scheme).unwrap_err();
        assert!(Error::from(err).is::<ContextError>(), "{scheme}");
    }
}

/// As with a source, the request fails and does not go around the proxy.
#[tokio::test]
async fn unusable_proxy_fails_the_request() {
    for (scheme, name) in [("s3", "HTTP_PROXY"), ("abs", "http_proxy")] {
        let mut env = storage_env(scheme, "http://storage.invalid");
        env.insert(name, "ftp://proxy.invalid");
        let transport = new_transport(&env).await;

        let ctx = Context::default().with_timeout(Duration::from_secs(20));
        let res = get(&transport, &ctx, &format!("{scheme}://bucket/object")).await;
        let err = res.err().unwrap();
        let text = format!("{err:?}");
        assert!(
            text.contains("proxyconnect tcp: unknown scheme \\\"ftp\\\""),
            "{scheme}: {text}"
        );
    }
}
