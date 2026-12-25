use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use bytes::Bytes;
use http::header::RANGE;
use http::{HeaderMap, Request, Response};
use imgproxy_env::Env;
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_gcs::{Config, Storage};
use imgproxy_storage_testsuite::{Delay, Object, Server, read_all, response};
use serde_json::{Value, json};

fn account(token_uri: &str) -> Value {
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = BASE64_STANDARD.encode(key.as_der().unwrap().as_ref());
    json!({
        "type": "service_account", "client_email": "a@example.com", "token_uri": token_uri,
        "private_key": format!("-----BEGIN PRIVATE KEY-----\n{der}\n-----END PRIVATE KEY-----\n"),
    })
}

fn new_storage(server: &Server, key: &str, env: &Env) -> Result<Storage, String> {
    let config = Config {
        endpoint: server.url().to_owned(),
        key: key.to_owned(),
        ..Config::default()
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Storage::new(&config, client, env).map_err(|err| err.to_string())
}

async fn start_storage() -> Server {
    Server::start(|req| Object::new("x").serve(req.headers())).await
}

/// Answers with the first response, then always with the second one.
async fn start_tokens(responses: [fn() -> Response<Bytes>; 2]) -> Server {
    let count = AtomicUsize::new(0);
    Server::start(move |_| responses[count.fetch_add(1, Ordering::Relaxed).min(1)]()).await
}

/// Requests an object and returns the token that the storage received.
async fn get(storage: &Storage, server: &Server) -> String {
    let object = storage
        .get_object(&Context::default(), &HeaderMap::new(), "b", "o", "")
        .await
        .unwrap();
    assert_eq!(object.status, 200);
    let requests = server.take_requests();
    let auth = requests[0].headers()["authorization"].to_str().unwrap();
    auth.trim_end().to_owned()
}

fn stale_token() -> Response<Bytes> {
    response(200, r#"{"access_token":"OLD","expires_in":180}"#)
}

fn good_token() -> Response<Bytes> {
    response(200, r#"{"access_token":"NEW","expires_in":3600}"#)
}

#[tokio::test]
async fn stale_token_is_refreshed_once_in_the_background() {
    let failure = || response(503, "");
    let stall = || {
        let mut res = good_token();
        res.extensions_mut().insert(Delay(Duration::from_secs(30)));
        res
    };

    for (next, last) in [
        (failure as fn() -> _, "Bearer OLD"),
        (stall, "Bearer OLD"),
        (good_token, "Bearer NEW"),
    ] {
        let server = start_storage().await;
        let tokens = start_tokens([stale_token, next]).await;
        let key = account(tokens.url()).to_string();
        let storage = new_storage(&server, &key, &Env::default()).unwrap();

        let requests = async {
            for _ in 0..2 {
                assert_eq!(get(&storage, &server).await, "Bearer OLD");
            }
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(get(&storage, &server).await, last);
            }
        };
        tokio::time::timeout(Duration::from_secs(5), requests)
            .await
            .expect("the requests waited for the refresh");
        assert_eq!(tokens.take_requests().len(), 2);
    }
}

#[tokio::test]
async fn empty_token_is_not_kept() {
    let server = start_storage().await;
    let tokens = start_tokens([|| response(200, "{}"), good_token]).await;
    let key = account(tokens.url()).to_string();
    let storage = new_storage(&server, &key, &Env::default()).unwrap();

    assert_eq!(get(&storage, &server).await, "Bearer");
    assert_eq!(get(&storage, &server).await, "Bearer NEW");
}

#[tokio::test]
async fn incomplete_service_account_is_an_error() {
    let server = start_storage().await;
    let error = |key: &Value| {
        new_storage(&server, &key.to_string(), &Env::default())
            .err()
            .unwrap_or_default()
    };

    let mut key = json!({"type": "service_account"});
    assert_eq!(
        error(&key),
        "error creating GCS transport: auth: email must be provided"
    );
    key["client_email"] = "a@example.com".into();
    assert_eq!(
        error(&key),
        "error creating GCS transport: auth: private key must be provided"
    );
}

#[tokio::test]
async fn credentials_file_of_the_env_is_used() {
    let server = start_storage().await;
    let tokens = Server::start(|_| {
        response(
            200,
            r#"{"access_token":"EXTERNAL","token_type":"Bearer","expires_in":3600,
                "issued_token_type":"urn:ietf:params:oauth:token-type:access_token"}"#,
        )
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let subject = dir.path().join("subject");
    std::fs::write(&subject, "SUBJECT").unwrap();
    let file = dir.path().join("credentials.json");
    let load = |credentials: Value| {
        std::fs::write(&file, credentials.to_string()).unwrap();
        let path = file.to_str().unwrap();
        let env = Env::from_pairs([("GOOGLE_APPLICATION_CREDENTIALS", path)]);
        new_storage(&server, "", &env)
    };

    let storage = load(json!({
        "type": "external_account", "audience": "audience",
        "subject_token_type": "urn:ietf:params:oauth:token-type:jwt",
        "token_url": tokens.url(), "credential_source": {"file": subject},
        "quota_project_id": "quota",
    }))
    .unwrap();
    assert_eq!(get(&storage, &server).await, "Bearer EXTERNAL");
    let request = tokens.take_requests().remove(0);
    assert!(String::from_utf8_lossy(request.body()).contains("SUBJECT"));

    load(json!({
        "type": "authorized_user", "client_id": "id", "client_secret": "s", "refresh_token": "r",
    }))
    .unwrap();
    for (kind, text) in [
        // The fields are missing: the file is used and not only looked at.
        ("authorized_user", "client_id"),
        ("gdch_service_account", "not supported by imgproxy-rs"),
        ("other", "credentials: unsupported filetype \"other\""),
    ] {
        let err = load(json!({"type": kind})).err().unwrap();
        assert!(err.contains(text), "{err}");
    }
}

/// The length and the end of these ranges wrap in Go.
#[tokio::test]
async fn largest_ranges() {
    let server = Server::start(|req: &Request<Bytes>| match req.headers().get(RANGE) {
        None => response(200, "0123456789"),
        Some(_) => {
            let mut res = response(206, "123456789");
            let range = "bytes 1-9/10".parse().unwrap();
            res.headers_mut().insert("content-range", range);
            res
        }
    })
    .await;
    let config = Config {
        endpoint: server.url().to_owned(),
        test_no_auth: true,
        ..Config::default()
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let storage = Storage::new(&config, client, &Env::default()).unwrap();

    for (range, sent, body) in [
        ("bytes=0-9223372036854775807", None, "0123456789"),
        (
            "bytes=1-9223372036854775807",
            Some("bytes=1-9223372036854775807"),
            "123456789",
        ),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(RANGE, range.parse().unwrap());
        let object = storage
            .get_object(&Context::default(), &headers, "b", "o", "")
            .await
            .unwrap();
        assert_eq!(object.status, 206);
        assert_eq!(read_all(object).await.unwrap(), body.as_bytes());

        let request = server.take_requests().remove(0);
        let received = request.headers().get(RANGE);
        assert_eq!(received.map(|value| value.to_str().unwrap()), sent);
    }
}
