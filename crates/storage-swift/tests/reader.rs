use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Request, Response};
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_swift::{Config, Storage};
use imgproxy_storage_testsuite::{
    Delay, Object, ReaderSuite, Server, read_all, reader_tests, response, send_direct, test_data,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const CONTAINER: &str = "test-container";
const KEY: &str = "test-object.txt";

fn fake_swift(req: &Request<Bytes>) -> Response<Bytes> {
    match req.uri().path() {
        "/v1" => login(req),
        "/storage/test-container/test-object.txt" | "/storage/denied/test-object.txt" => {
            Object::new(test_data()).serve(req.headers())
        }
        _ => response(404, "not found"),
    }
}

fn login(req: &Request<Bytes>) -> Response<Bytes> {
    let host = req.headers()["host"].to_str().unwrap();
    let mut res = response(200, "");
    let headers = res.headers_mut();
    headers.insert(
        "x-storage-url",
        format!("http://{host}/storage").parse().unwrap(),
    );
    headers.insert("x-auth-token", "TOKEN".parse().unwrap());
    res
}

async fn new_storage(url: &str, change: impl FnOnce(&mut Config)) -> Storage {
    let mut config = Config {
        auth_url: format!("{url}/v1"),
        username: "user".to_owned(),
        api_key: "key".to_owned(),
        ..Config::default()
    };
    change(&mut config);

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Storage::new(&config, client).await.unwrap()
}

async fn setup_with_server() -> (ReaderSuite, Server) {
    let server = Server::start(fake_swift).await;
    let suite = ReaderSuite {
        storage: Arc::new(new_storage(server.url(), |_| {}).await),
        container: CONTAINER.to_owned(),
        object_key: KEY.to_owned(),
        data: test_data(),
        // The storage answers 200 to a request for a range.
        skip_partial_content_checks: true,
    };
    (suite, server)
}

async fn setup() -> ReaderSuite {
    setup_with_server().await.0
}

reader_tests!(setup);

#[tokio::test]
async fn denied_container_bypass() {
    let (suite, server) = setup_with_server().await;

    suite
        .require_denied_container_bypass_blocked(
            &server,
            "denied",
            async |denied| {
                let storage = new_storage(server.url(), |c| c.denied_buckets = denied).await;
                Arc::new(storage) as Arc<dyn Reader>
            },
            send_direct,
        )
        .await;
}

#[tokio::test]
async fn dot_segments() {
    let (suite, server) = setup_with_server().await;
    suite.require_dot_segments_not_sent(&server).await;

    // The slash of a container is not escaped.
    let response = suite
        .storage
        .get_object(
            &Context::default(),
            &HeaderMap::new(),
            "x/../denied",
            KEY,
            "",
        )
        .await
        .unwrap();
    assert_eq!(response.status, 404);
    assert!(server.take_requests().is_empty());
}

#[tokio::test]
async fn repeats_a_request_after_the_connect_timeout() {
    let is_slow = AtomicBool::new(true);
    let server = Server::start(move |req| {
        let mut res = fake_swift(req);
        if req.uri().path() != "/v1" && is_slow.swap(false, Ordering::Relaxed) {
            res.extensions_mut().insert(Delay(Duration::from_secs(20)));
        }
        res
    })
    .await;
    let storage = new_storage(server.url(), |c| {
        c.connect_timeout = time::Duration::milliseconds(500);
    })
    .await;

    let response = storage
        .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
        .await
        .unwrap();
    assert_eq!(read_all(response).await.unwrap(), test_data());
}

#[tokio::test]
async fn reason_of_the_server_is_in_the_error() {
    let server = Server::start(|req| {
        if req.uri().path() == "/v1" {
            return login(req);
        }
        let mut res = response(500, "");
        res.extensions_mut()
            .insert(hyper::ext::ReasonPhrase::from_static(b"Broken Disk"));
        res
    })
    .await;
    let storage = new_storage(server.url(), |_| {}).await;

    let res = storage
        .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
        .await;
    assert_eq!(
        res.err().unwrap().to_string(),
        "error opening swift object: HTTP Error: 500: 500 Broken Disk"
    );
}

#[tokio::test]
async fn zero_timeouts_are_the_default_ones() {
    let server = Server::start(fake_swift).await;
    let storage = new_storage(server.url(), |c| {
        c.connect_timeout = time::Duration::ZERO;
        c.timeout = time::Duration::ZERO;
    })
    .await;

    let response = storage
        .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
        .await
        .unwrap();
    assert_eq!(read_all(response).await.unwrap(), test_data());
}

#[tokio::test]
async fn body_without_data_times_out() {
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
    let storage = new_storage(&url, |c| c.timeout = time::Duration::milliseconds(200)).await;

    let response = storage
        .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
        .await
        .unwrap();
    let err = read_all(response).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
    assert_eq!(err.to_string(), "Timeout when reading or writing data");
}
