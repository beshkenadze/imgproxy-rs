use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderMap, Request, Response};
use imgproxy_env::Env;
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_abs::{Config, Storage};
use imgproxy_storage_testsuite::{
    Object, ReaderSuite, Server, read_all, reader_tests, response, send_direct, test_data,
};

const CONTAINER: &str = "test-container";
const KEY: &str = "test-object.txt";

fn fake_abs(req: &Request<Bytes>) -> Response<Bytes> {
    match req.uri().path() {
        "/test-container/test-object.txt" | "/denied/test-object.txt" => {
            let mut headers = req.headers().clone();
            if let Some(range) = headers.remove("x-ms-range") {
                headers.insert("range", range);
            }
            Object::new(test_data()).serve(&headers)
        }
        _ => response(404, "not found"),
    }
}

fn storage(server: &Server, denied: Vec<String>) -> Arc<dyn Reader> {
    let mut config = Config::default();
    config.endpoint = server.url().to_owned();
    config.name = "testaccount".to_owned();
    config.key = "dGVzdGtleQ==".to_owned();
    config.denied_buckets = denied;

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Arc::new(Storage::new(&config, client, &Env::default()).unwrap())
}

async fn setup_with_server() -> (ReaderSuite, Server) {
    let server = Server::start(fake_abs).await;
    let suite = ReaderSuite {
        storage: storage(&server, Vec::new()),
        container: CONTAINER.to_owned(),
        object_key: KEY.to_owned(),
        data: test_data(),
        skip_partial_content_checks: false,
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
            async |denied| storage(&server, denied),
            send_direct,
        )
        .await;
}

/// The keys with a dot segment between others are in `go.json`.
#[tokio::test]
async fn dot_key_is_not_sent() {
    let (suite, server) = setup_with_server().await;

    for key in [".", ".."] {
        let response = suite
            .storage
            .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, key, "")
            .await
            .unwrap();
        assert_eq!(response.status, 404);
        assert!(server.take_requests().is_empty(), "{key}");
    }
}

/// Such a name is valid and is not in the denied list. The URL parser would
/// remove these characters.
#[tokio::test]
async fn denied_container_with_control_characters() {
    let server = Server::start(fake_abs).await;
    let storage = storage(&server, vec!["denied".to_owned()]);

    for container in ["denied\n", "\tdenied", "denied\r", " denied"] {
        let response = storage
            .get_object(&Context::default(), &HeaderMap::new(), container, KEY, "")
            .await
            .unwrap();
        assert_eq!(response.status, 404, "{container:?}");
        for req in server.take_requests() {
            assert!(!req.uri().path().starts_with("/denied/"), "{container:?}");
        }
    }
}

#[tokio::test]
async fn reason_of_the_server_is_in_the_error() {
    let server = Server::start(|_| {
        let mut res = response(404, "");
        res.extensions_mut()
            .insert(hyper::ext::ReasonPhrase::from_static(
                b"The blob is not here.",
            ));
        res
    })
    .await;

    let response = storage(&server, Vec::new())
        .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
        .await
        .unwrap();
    let text = String::from_utf8(read_all(response).await.unwrap()).unwrap();
    assert!(
        text.contains("RESPONSE 404: 404 The blob is not here.\n"),
        "{text}"
    );
}
