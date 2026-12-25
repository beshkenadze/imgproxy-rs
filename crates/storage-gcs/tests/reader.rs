use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderMap, Request, Response};
use imgproxy_env::Env;
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_gcs::{Config, Storage};
use imgproxy_storage_testsuite::{
    Object, ReaderSuite, Server, reader_tests, response, send_direct, test_data,
};

const CONTAINER: &str = "test-container";
const KEY: &str = "test-object.txt";

fn fake_gcs(req: &Request<Bytes>) -> Response<Bytes> {
    match req.uri().path() {
        "/test-container/test-object.txt" | "/denied/test-object.txt" => {
            Object::new(test_data()).serve(req.headers())
        }
        _ => response(404, "not found"),
    }
}

fn storage(server: &Server, denied: Vec<String>) -> Arc<dyn Reader> {
    let config = Config {
        endpoint: format!("{}/storage/v1/", server.url()),
        test_no_auth: true,
        denied_buckets: denied,
        ..Config::default()
    };

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Arc::new(Storage::new(&config, client, &Env::default()).unwrap())
}

async fn setup_with_server() -> (ReaderSuite, Server) {
    let server = Server::start(fake_gcs).await;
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

/// The keys with dot segments are in `go.json`.
#[tokio::test]
async fn dot_bucket_is_not_sent() {
    let (suite, server) = setup_with_server().await;

    for bucket in [".", ".."] {
        let response = suite
            .storage
            .get_object(&Context::default(), &HeaderMap::new(), bucket, KEY, "")
            .await
            .unwrap();
        assert_eq!(response.status, 404);
        assert!(server.take_requests().is_empty(), "{bucket}");
    }
}

#[tokio::test]
async fn emulator_host_is_the_default_endpoint() {
    let server = Server::start(fake_gcs).await;
    let host = server.url().trim_start_matches("http://");
    let env = Env::from_pairs([("STORAGE_EMULATOR_HOST", host)]);

    let config = Config {
        test_no_auth: true,
        ..Config::default()
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let storage = Storage::new(&config, client, &env).unwrap();

    let response = storage
        .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
        .await
        .unwrap();
    assert_eq!(response.status, 200);
}
