//! Replays `testdata/go.json` and compares the answers with the ones of the Go
//! storage. `testdata/generate/main.go` writes the file.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, Request, Response};
use imgproxy_env::Env;
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_gcs::{Config, Storage};
use imgproxy_storage_testsuite::{Object, Server, Truncated, response};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn convert_response(res: &Value) -> Response<Bytes> {
    let body = text(&res["body"]);
    let cut = res["cut"].as_u64().unwrap() as usize;

    let sent = if cut > 0 { &body[..cut] } else { body };
    let mut out = response(res["status"].as_u64().unwrap() as u16, sent.to_owned());
    for (name, value) in res["headers"].as_object().unwrap() {
        let name: HeaderName = name.parse().unwrap();
        out.headers_mut().insert(name, text(value).parse().unwrap());
    }
    // Go guesses a missing type.
    if !out.headers().contains_key("content-type") {
        let value = "text/plain; charset=utf-8".parse().unwrap();
        out.headers_mut().insert("content-type", value);
    }
    if cut > 0 {
        out.headers_mut()
            .insert("content-length", body.len().into());
        out.extensions_mut().insert(Truncated);
    }
    out
}

fn header<'a>(req: &'a Request<Bytes>, name: &str) -> &'a str {
    req.headers()
        .get(name)
        .map(|value| value.to_str().unwrap())
        .unwrap_or_default()
}

async fn get(ctx: &Context, storage: &Storage, case: &Value) -> Value {
    let mut headers = HeaderMap::new();
    for (name, value) in case["request"].as_object().into_iter().flatten() {
        let name: HeaderName = name.parse().unwrap();
        headers.insert(name, text(value).parse().unwrap());
    }

    let mut out = json!({
        "status": 0, "headers": {}, "body": "", "error": "", "read_error": "",
    });
    let [bucket, key, query] = ["bucket", "key", "query"].map(|name| text(&case[name]));
    match storage.get_object(ctx, &headers, bucket, key, query).await {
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

async fn replay(case: &Value) -> Option<String> {
    let responses = case["responses"].as_array().unwrap().clone();
    let count = AtomicUsize::new(0);
    let server = Server::start(move |_| {
        let i = count.fetch_add(1, Ordering::Relaxed);
        convert_response(&responses[i.min(responses.len() - 1)])
    })
    .await;

    let config = Config {
        endpoint: format!("{}/storage/v1/", server.url()),
        test_no_auth: true,
        ..Config::default()
    };
    let storage = Storage::new(&config, client(), &Env::default()).unwrap();

    let mut actual = get(&Context::default(), &storage, case).await;
    actual["requests"] = server
        .take_requests()
        .iter()
        .map(|req| {
            json!({
                "url": req.uri().to_string(), "range": header(req, "range"),
                "auth": header(req, "authorization"),
                "quota": header(req, "x-goog-user-project"),
            })
        })
        .collect();

    let mut expected = case.clone();
    for name in ["name", "responses", "bucket", "key", "query", "request"] {
        expected.as_object_mut().unwrap().remove(name);
    }
    // The end of the text of the Go date parser.
    if let Some((start, _)) = text(&expected["error"]).split_once(" as \"Mon") {
        expected["error"] = start.into();
    }

    let name = &case["name"];
    (actual != expected).then(|| format!("{name}\nGo:   {expected}\nRust: {actual}\n"))
}

#[tokio::test]
async fn same_results_as_go() {
    let data: Value = serde_json::from_str(include_str!("../testdata/go.json")).unwrap();

    let mut failures = Vec::new();
    for case in data["cases"].as_array().unwrap() {
        failures.extend(replay(case).await);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn pem(label: &str, der: &[u8]) -> String {
    let data = BASE64_STANDARD.encode(der);
    format!("-----BEGIN {label}-----\n{data}\n-----END {label}-----\n")
}

fn form(req: &Request<Bytes>) -> BTreeMap<String, String> {
    std::str::from_utf8(req.body())
        .unwrap()
        .split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap();
            let value = percent_decode_str(value).decode_utf8().unwrap();
            (name.to_owned(), value.into_owned())
        })
        .collect()
}

/// Checks the signature and returns the header and the claims.
fn decode_jwt(jwt: &str, key: &KeyPair) -> (Value, Value) {
    let (message, signature) = jwt.rsplit_once('.').unwrap();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
        .verify(
            message.as_bytes(),
            &BASE64_URL_SAFE_NO_PAD.decode(signature).unwrap(),
        )
        .unwrap();

    let decode =
        |part| serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap();
    let (header, claims) = message.split_once('.').unwrap();
    (decode(header), decode(claims))
}

#[tokio::test]
async fn same_tokens_as_go() {
    const GOOD: &str = r#"{"access_token":"T","token_type":"Bearer","expires_in":3600}"#;

    let data: Value = serde_json::from_str(include_str!("../testdata/go.json")).unwrap();

    let key = Arc::new(KeyPair::generate(KeySize::Rsa2048).unwrap());
    let pkcs8 = key.as_der().unwrap();
    // PKCS #1 is the part of PKCS #8 after a fixed header.
    let pkcs1 = &pkcs8.as_ref()[26..];

    let large = format!(r#"{{"pad":"{}","access_token":"T"}}"#, "x".repeat(1 << 20));
    let id_token = |jwt| format!(r#"{{"access_token":"T","expires_in":3600,"id_token":"{jwt}"}}"#);

    for expected in data["tokens"].as_array().unwrap() {
        let name = text(&expected["name"]);

        let (status, body) = match name {
            "no token type" => (200, r#"{"access_token":"T","expires_in":3600}"#),
            "token error" => (400, r#"{"error":"invalid_grant","error_description":"d"}"#),
            "token 500" => (500, "x"),
            "not json token" => (200, "x"),
            "redirect" => (307, ""),
            "large answer" => (200, large.as_str()),
            "id token of two parts" => (200, &*id_token("a.b")),
            "id token not base64" => (200, &*id_token("a.?.c")),
            "id token not json" => (200, &*id_token("a.eA.c")),
            "id token without claims" => (200, &*id_token("a..c")),
            "id token of other types" => (200, &*id_token("a.eyJhdWQiOlsiYSJdfQ.c")),
            "id token without expiry" => (200, &*id_token("a.e30.c")),
            "id token expired" => (200, &*id_token("a.eyJleHAiOjF9.c")),
            _ => (200, GOOD),
        };
        let body = body.to_owned();
        let tokens = Server::start(move |_| {
            let mut res = response(status, body.clone());
            let location = "/other".parse().unwrap();
            res.headers_mut().insert("location", location);
            res
        })
        .await;
        let server = Server::start(|req| Object::new("x").serve(req.headers())).await;

        let mut account = json!({
            "type": "service_account", "project_id": "p", "private_key_id": "kid",
            "private_key": pem("PRIVATE KEY", pkcs8.as_ref()),
            "client_email": "a@example.com", "token_uri": tokens.url(),
        });
        match name {
            "pkcs1" => account["private_key"] = pem("RSA PRIVATE KEY", pkcs1).into(),
            "bad key" => account["private_key"] = "x".into(),
            "quota project" => account["quota_project_id"] = "q".into(),
            "universe" => account["universe_domain"] = "example.com".into(),
            "user" => account = json!({"type": "authorized_user"}),
            "no type" => account["type"] = "".into(),
            _ => {}
        }

        let config = Config {
            endpoint: server.url().to_owned(),
            key: match name {
                "not json" => "x".to_owned(),
                _ => account.to_string(),
            },
            ..Config::default()
        };
        // Only the start of the texts of the JSON and key parsers is the same.
        let same_start = |actual: &str, expected: &str| {
            let end = [
                "invalid character",
                ". Tried",
                "unexpected end of JSON",
                "json: cannot unmarshal",
            ]
            .iter()
            .find_map(|end| expected.find(end))
            .unwrap_or(expected.len());
            let is_cut = end < expected.len();
            let expected = expected[..end].replace("SERVER", server.url());
            assert!(actual.starts_with(&expected), "{name}: {actual} {expected}");
            assert!(is_cut || actual == expected, "{name}: {actual}");
            assert_eq!(actual.is_empty(), expected.is_empty(), "{name}: {actual}");
        };

        let storage = match Storage::new(&config, client(), &Env::default()) {
            Ok(storage) => storage,
            Err(err) => {
                same_start(&err.to_string(), text(&expected["new_error"]));
                continue;
            }
        };
        assert_eq!(expected["new_error"], "", "{name}");

        let case = json!({"bucket": "bucket", "key": "object", "query": ""});
        if ["token 500", "id token without claims"].contains(&name) {
            let ctx = Context::default().with_timeout(Duration::from_secs(4));
            let result = get(&ctx, &storage, &case).await;
            same_start(text(&result["error"]), text(&expected["get_error"]));
            assert!(tokens.take_requests().len() > 1);
            continue;
        }

        let ctx = Context::default();
        get(&ctx, &storage, &case).await;
        let result = get(&ctx, &storage, &case).await;
        same_start(text(&result["error"]), text(&expected["get_error"]));

        let requests = tokens.take_requests();
        assert_eq!(requests.len() as u64, expected["requests"], "{name}");
        if let Some(req) = requests.first() {
            assert_eq!(header(req, "content-type"), expected["content_type"]);
            let form = form(req);
            assert_eq!(form["grant_type"], expected["form"]);

            let (header, mut claims) = decode_jwt(&form["assertion"], &key);
            assert_eq!(header, expected["header"], "{name}");
            assert_eq!(claims["aud"], tokens.url());
            claims["aud"] = "TOKENS".into();
            claims["exp"] =
                (claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap()).into();
            claims["iat"] = 0.into();
            assert_eq!(claims, expected["claims"], "{name}");
        }
        if let Some(req) = server.take_requests().first() {
            assert_eq!(header(req, "authorization"), expected["auth"], "{name}");
            assert_eq!(header(req, "x-goog-user-project"), expected["quota"]);
        }
    }
}
