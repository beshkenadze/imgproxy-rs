//! Replays the objects of `testdata/go.json` and compares the answers with the
//! ones of the Go storage. `testdata/generate/main.go` writes the file.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use bytes::Bytes;
use common::{client, env};
use http::{HeaderMap, HeaderValue, Request, Response};
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_s3::{Config, Storage};
use imgproxy_storage_testsuite::{Server, response};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

fn serve_s3(objects: &Value, req: &Request<Bytes>) -> Response<Bytes> {
    let key = req.uri().path().trim_start_matches("/bucket/");
    let object = objects.get(key).unwrap_or(&objects["missing"]);

    let body = object["body"].as_str().unwrap_or_default();
    let mut res = response(
        object["status"].as_u64().unwrap() as u16,
        BASE64_STANDARD.decode(body).unwrap(),
    );
    let headers = res.headers_mut();
    for (name, value) in object["headers"].as_object().unwrap() {
        let name: http::HeaderName = name.parse().unwrap();
        let value = value.as_str().unwrap().as_bytes();
        headers.insert(name, HeaderValue::from_bytes(value).unwrap());
    }
    headers.insert("x-amz-request-id", "REQ".parse().unwrap());
    headers.insert("x-amz-id-2", "HOST".parse().unwrap());
    res
}

/// The wrapped key is the encryption context.
fn serve_kms(req: &Request<Bytes>) -> Response<Bytes> {
    assert_eq!(req.headers()["x-amz-target"], "TrentService.Decrypt");
    let body: Value = serde_json::from_slice(req.body()).unwrap();
    assert!(body.get("KeyId").is_none());

    let context: BTreeMap<String, String> =
        serde_json::from_value(body["EncryptionContext"].clone()).unwrap();
    let wrapped = BASE64_STANDARD.encode(serde_json::to_vec(&context).unwrap());

    let mut res = if body["CiphertextBlob"] == wrapped {
        let key = BASE64_STANDARD.encode([7; 32]);
        response(200, json!({"KeyId": "key", "Plaintext": key}).to_string())
    } else {
        let err = json!({"__type": "InvalidCiphertextException", "message": "wrong context"});
        response(400, err.to_string())
    };
    res.headers_mut()
        .insert("x-amzn-requestid", "KMSREQ".parse().unwrap());
    res
}

async fn run(storage: &Storage, key: &str, decrypt: bool) -> Value {
    let mut out = json!({
        "key": key, "decrypt": decrypt, "status": 0,
        "headers": {}, "body": "", "error": "", "read_error": "",
    });

    let res = storage
        .get_object(&Context::default(), &HeaderMap::new(), "bucket", key, "")
        .await;
    match res {
        Err(err) => out["error"] = err.to_string().into(),
        Ok(object) => {
            out["status"] = object.status.as_u16().into();
            out["headers"] = object
                .headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_str().unwrap().into()))
                .collect::<serde_json::Map<_, _>>()
                .into();
            if let Some(mut body) = object.body {
                let mut data = Vec::new();
                if let Err(err) = body.read_to_end(&mut data).await {
                    out["read_error"] = err.to_string().into();
                }
                out["body"] = String::from_utf8(data).unwrap().into();
            }
        }
    }

    out
}

#[tokio::test]
async fn same_results_as_go() {
    let data = include_str!("../testdata/go.json");
    let mut data: Value = serde_json::from_str(data).unwrap();
    let objects = Arc::new(data["objects"].take());

    let s3 = Server::start(move |req| serve_s3(&objects, req)).await;
    let kms = Server::start(serve_kms).await;
    let env = env(&[
        ("AWS_REGION", "us-east-1"),
        ("AWS_ENDPOINT_URL_S3", s3.url()),
        ("AWS_ENDPOINT_URL_KMS", kms.url()),
    ]);

    let mut storages = HashMap::new();
    for decrypt in [false, true] {
        let mut config = Config::default();
        config.endpoint = s3.url().to_owned();
        config.decryption_client_enabled = decrypt;
        storages.insert(
            decrypt,
            Storage::new(&config, client(), &env).await.unwrap(),
        );
    }

    let mut failures = Vec::new();
    for expected in data["results"].as_array().unwrap() {
        let key = expected["key"].as_str().unwrap();
        let decrypt = expected["decrypt"].as_bool().unwrap();

        let actual = run(&storages[&decrypt], key, decrypt).await;
        if actual != *expected {
            failures.push(format!("Go:   {expected}\nRust: {actual}\n"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
