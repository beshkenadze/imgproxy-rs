//! Port of `server/responsewriter/writer_test.go`, and tests of the parts of
//! `net/http` that `HttpResponseWriter` reproduces.

use std::time::{Duration, SystemTime};

use http::{HeaderMap, HeaderName, HeaderValue, Method, Response};
use http_body_util::BodyExt;
use imgproxy_env::Env;
use imgproxy_httpheaders as httpheaders;
use imgproxy_responsewriter::{
    CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY_MEDIA, Config, Factory, HttpResponseWriter,
    PendingResponse, ResponseBody, WriteDeadline, WriteError, Writer, new_response,
};
use tokio_util::sync::CancellationToken;

fn new_http(method: Method) -> (HttpResponseWriter, PendingResponse, CancellationToken) {
    let disconnected = CancellationToken::new();
    let (rw, response) = new_response(&method, WriteDeadline::default(), disconnected.clone());
    (rw, response, disconnected)
}

fn new_writer(config: &Config) -> (Writer, PendingResponse) {
    let (rw, response, _) = new_http(Method::GET);
    (
        Factory::new(config, &Env::default())
            .unwrap()
            .new_writer(rw),
        response,
    )
}

fn headers(items: &[(&str, &str)]) -> HeaderMap {
    items
        .iter()
        .map(|(k, v)| {
            (
                k.parse::<HeaderName>().unwrap(),
                v.parse::<HeaderValue>().unwrap(),
            )
        })
        .collect()
}

async fn body(response: Response<ResponseBody>) -> Vec<u8> {
    let body = response.into_body().collect().await.unwrap();
    body.to_bytes().to_vec()
}

fn config() -> Config {
    Config {
        default_ttl: 0,
        ..Config::default()
    }
}

fn ttl_config(default_ttl: i64) -> Config {
    Config {
        default_ttl,
        ..Config::default()
    }
}

fn passthrough_config() -> Config {
    Config {
        cache_control_passthrough: true,
        ..ttl_config(3600)
    }
}

/// Checks the headers of a 200, which are `expected` plus the default CSP.
fn check(
    name: &str,
    config: Config,
    origin: HeaderMap,
    f: impl FnOnce(&mut Writer),
    expected: &[(&str, &str)],
) {
    let (mut w, _response) = new_writer(&config);
    w.set_origin_headers(origin);
    f(&mut w);
    w.write_header(200);

    let mut expected = headers(expected);
    expected
        .entry(httpheaders::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(CONTENT_SECURITY_POLICY));
    assert_eq!(*w.header(), expected, "{name}");
}

/// Go compares with a value taken before the call, which can be a second off.
fn check_max_age(
    name: &str,
    config: Config,
    origin: HeaderMap,
    f: impl FnOnce(&mut Writer),
    at: SystemTime,
) {
    let (mut w, _response) = new_writer(&config);
    w.set_origin_headers(origin);
    f(&mut w);
    w.write_header(200);

    let value = w.header()[httpheaders::CACHE_CONTROL].to_str().unwrap();
    let max_age: u64 = value
        .strip_prefix("max-age=")
        .and_then(|v| v.strip_suffix(", public"))
        .unwrap()
        .parse()
        .unwrap();
    let left = at.duration_since(SystemTime::now()).unwrap().as_secs();
    assert!((left..=left + 1).contains(&max_age), "{name}: {value}");
}

#[test]
fn header_cases() {
    const CC: &str = httpheaders::CACHE_CONTROL;
    const CT: &str = httpheaders::CONTENT_TYPE;
    const CSP: &str = httpheaders::CONTENT_SECURITY_POLICY;
    let none = HeaderMap::new;

    check(
        "MinimalHeaders",
        config(),
        none(),
        |_| {},
        &[(CC, "no-cache")],
    );
    check(
        "PassthroughCacheControl",
        passthrough_config(),
        headers(&[(CC, "no-cache, no-store, must-revalidate")]),
        |_| {},
        &[(CC, "no-cache, no-store, must-revalidate")],
    );

    let hour_ago = httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(3600));
    check(
        "PassthroughCacheControlExpiredInThePast",
        passthrough_config(),
        headers(&[(httpheaders::EXPIRES, &hour_ago)]),
        |_| {},
        &[(CC, "max-age=3600, public")],
    );

    let canonical = |set_canonical_header| Config {
        set_canonical_header,
        ..ttl_config(3600)
    };
    check(
        "Canonical_ValidURL",
        canonical(true),
        none(),
        |w| w.set_canonical("https://example.com/image.jpg"),
        &[
            (CC, "max-age=3600, public"),
            (
                httpheaders::LINK,
                "<https://example.com/image.jpg>; rel=\"canonical\"",
            ),
        ],
    );
    check(
        "Canonical_InvalidURL",
        canonical(true),
        none(),
        |w| w.set_canonical("local:///image.jpg"),
        &[(CC, "max-age=3600, public")],
    );
    check(
        "WriteCanonical_Disabled",
        canonical(false),
        none(),
        |w| w.set_canonical("https://example.com/image.jpg"),
        &[(CC, "max-age=3600, public")],
    );
    check(
        "SetMaxAgeTTL",
        Config {
            fallback_image_ttl: 1,
            ..ttl_config(3600)
        },
        none(),
        Writer::set_is_fallback_image,
        &[(CC, "max-age=1, public")],
    );
    check(
        "PassthroughHeaders",
        config(),
        headers(&[("X-Test", "foo"), ("X-Test", "bar")]),
        |w| w.passthrough(&["X-Test"]),
        &[("X-Test", "foo"), ("X-Test", "bar"), (CC, "no-cache")],
    );
    check(
        "CopyFromHeaders",
        config(),
        none(),
        |w| w.copy_from(&headers(&[("X-From", "baz")]), &["X-From"]),
        &[("X-From", "baz"), (CC, "no-cache")],
    );
    check(
        "WriteContentLength",
        config(),
        none(),
        |w| w.set_content_length(123),
        &[(httpheaders::CONTENT_LENGTH, "123"), (CC, "no-cache")],
    );
    check(
        "WriteContentType",
        config(),
        none(),
        |w| w.set_content_type("image/png"),
        &[(CT, "image/png"), (CC, "no-cache")],
    );
    check(
        "SetMaxAgeFromExpiresZero",
        ttl_config(3600),
        none(),
        |w| w.set_expires(None),
        &[(CC, "max-age=3600, public")],
    );
    for mime in ["video/mp4", "audio/mpeg"] {
        check(
            "MediaCSP",
            config(),
            none(),
            |w| w.set_content_type(mime),
            &[
                (CT, mime),
                (CC, "no-cache"),
                (CSP, CONTENT_SECURITY_POLICY_MEDIA),
            ],
        );
    }
}

#[test]
fn header_cases_with_expires() {
    let expires = SystemTime::now() + Duration::from_secs(100_000_000);
    let short_expires = SystemTime::now() + Duration::from_secs(10);

    check_max_age(
        "PassthroughCacheControlExpires",
        passthrough_config(),
        headers(&[(
            httpheaders::EXPIRES,
            &httpdate::fmt_http_date(expires + Duration::from_secs(1)),
        )]),
        |_| {},
        expires,
    );
    check_max_age(
        "SetMaxAgeExpires",
        ttl_config(i32::MAX.into()),
        HeaderMap::new(),
        |w| w.set_expires(Some(expires)),
        expires,
    );
    check_max_age(
        "SetMaxAgeTTLOutlivesExpires",
        Config {
            fallback_image_ttl: 600,
            ..ttl_config(i32::MAX.into())
        },
        HeaderMap::new(),
        |w| {
            w.set_is_fallback_image();
            w.set_expires(Some(short_expires));
        },
        short_expires,
    );
}

#[test]
fn error_response_has_no_cache_control() {
    let (mut w, _response) = new_writer(&ttl_config(3600));
    w.write_header(404);
    assert!(!w.header().contains_key(httpheaders::CACHE_CONTROL));

    let (mut w, _response) = new_writer(&Config {
        fallback_image_ttl: 5,
        ..ttl_config(3600)
    });
    w.set_is_fallback_image();
    w.write_header(404);
    assert_eq!(w.header()[httpheaders::CACHE_CONTROL], "max-age=5, public");
}

#[test]
fn own_headers_win() {
    let (mut w, _response) = new_writer(&ttl_config(3600));
    w.header()
        .insert(httpheaders::CACHE_CONTROL, HeaderValue::from_static("mine"));
    w.write_header(200);

    assert_eq!(w.header()[httpheaders::CACHE_CONTROL], "mine");
}

#[test]
fn config_from_env() {
    let env = Env::from_pairs([
        ("IMGPROXY_TTL", "5"),
        ("IMGPROXY_WRITE_RESPONSE_TIMEOUT", "0"),
    ]);
    let config = Config::load_from_env(&env).unwrap();
    assert_eq!(config.default_ttl, 5);

    let err = config.validate(&env).unwrap_err().to_string();
    assert!(err.contains("IMGPROXY_WRITE_RESPONSE_TIMEOUT"), "{err}");
}

#[tokio::test]
async fn small_response_gets_content_length() {
    let (mut rw, response, disconnected) = new_http(Method::GET);
    rw.write_header(201);
    rw.write("hello ").await.unwrap();
    rw.write("world").await.unwrap();
    rw.header().insert("x-late", HeaderValue::from_static("1"));
    rw.finish().await;

    let response = response.await.unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(response.headers()["content-length"], "11");
    assert!(!response.headers().contains_key("x-late"));
    assert_eq!(body(response).await, b"hello world");
    assert!(!disconnected.is_cancelled());
}

#[tokio::test]
async fn nothing_written_is_a_plain_200() {
    let (mut rw, response, _) = new_http(Method::GET);
    rw.finish().await;

    let response = response.await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-length"], "0");
}

#[tokio::test]
async fn large_response_is_streamed() {
    let (mut rw, response, _) = new_http(Method::GET);
    let handler = async {
        for _ in 0..10 {
            rw.write(vec![b'a'; 3000]).await.unwrap();
            rw.write("b").await.unwrap();
        }
        rw.finish().await;
    };
    let client = async {
        let response = response.await.unwrap();
        assert!(!response.headers().contains_key("content-length"));
        body(response).await
    };

    let ((), body) = tokio::join!(handler, client);
    assert_eq!(body.len(), 30_010);
    assert_eq!(&body[2999..3002], b"aba");
}

#[tokio::test]
async fn dropped_writer_aborts_the_response() {
    let (mut rw, response, _) = new_http(Method::GET);
    rw.write("small").await.unwrap();
    drop(rw);
    assert!(response.await.is_err());

    let (mut rw, response, _) = new_http(Method::GET);
    rw.write(vec![b'a'; 3000]).await.unwrap();
    drop(rw);
    let response = response.await.unwrap();
    assert!(response.into_body().collect().await.is_err());
}

#[tokio::test]
async fn bodiless_responses() {
    let (mut rw, response, disconnected) = new_http(Method::GET);
    rw.header()
        .extend(headers(&[("content-type", "a/b"), ("content-length", "5")]));
    rw.write_header(304);
    assert_eq!(rw.write("a").await, Err(WriteError::BodyNotAllowed));
    rw.finish().await;
    let response = response.await.unwrap();
    assert!(response.headers().is_empty());
    assert!(body(response).await.is_empty());

    let (mut rw, response, _) = new_http(Method::HEAD);
    rw.write(" ").await.unwrap();
    rw.finish().await;
    let response = response.await.unwrap();
    assert_eq!(response.headers()["content-length"], "1");
    assert!(body(response).await.is_empty());

    assert!(!disconnected.is_cancelled());
}

#[tokio::test]
async fn content_length_is_enforced() {
    let (mut rw, response, _) = new_http(Method::GET);
    rw.header().extend(headers(&[("content-length", "3")]));
    rw.write("abc").await.unwrap();
    assert_eq!(rw.write("d").await, Err(WriteError::ContentLength));
    rw.finish().await;

    assert_eq!(body(response.await.unwrap()).await, b"abc");
}

#[tokio::test]
async fn client_disconnect() {
    let (mut rw, response, disconnected) = new_http(Method::GET);
    drop(response);
    assert!(disconnected.is_cancelled());
    rw.write(vec![0; 3000]).await.unwrap();
    assert_eq!(rw.write(vec![0; 3000]).await, Err(WriteError::Closed));

    let (mut rw, response, disconnected) = new_http(Method::GET);
    rw.write(vec![0; 3000]).await.unwrap();
    drop(response.await.unwrap());
    assert!(disconnected.is_cancelled());
    assert_eq!(rw.write(vec![0; 3000]).await, Err(WriteError::Closed));
}
