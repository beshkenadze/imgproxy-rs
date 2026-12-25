//! Replays `testdata/go.json` and compares the answers with the ones of the Go
//! storage. `testdata/generate/main.go` writes the file.

use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use http::{HeaderMap, HeaderName, Response};
use hyper::ext::ReasonPhrase;
use imgproxy_env::Env;
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_abs::{Config, Storage};
use imgproxy_storage_testsuite::{Server, read_all, response};
use serde_json::{Value, json};

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn convert_response(res: &Value) -> Response<Bytes> {
    let body = text(&res["body"]).to_owned();
    let mut out = response(res["status"].as_u64().unwrap() as u16, body);
    for (name, value) in res["headers"].as_object().unwrap() {
        let name: HeaderName = name.parse().unwrap();
        out.headers_mut().insert(name, text(value).parse().unwrap());
    }
    // Go has the older text for this status.
    if out.status() == 416 {
        let reason = ReasonPhrase::from_static(b"Requested Range Not Satisfiable");
        out.extensions_mut().insert(reason);
    }
    // Go guesses a missing type.
    if !out.headers().contains_key("content-type") {
        let value = "text/plain; charset=utf-8".parse().unwrap();
        out.headers_mut().insert("content-type", value);
    }
    out
}

fn config(server: &Server, path: &str) -> Config {
    let mut config = Config::default();
    config.endpoint = format!("{}{path}", server.url());
    config.name = "testaccount".to_owned();
    config.key = "dGVzdGtleQ==".to_owned();
    config
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

async fn replay(case: &Value) -> Option<String> {
    let responses = case["responses"].as_array().unwrap().clone();
    let count = AtomicUsize::new(0);
    let server = Server::start(move |_| {
        let i = count.fetch_add(1, Ordering::Relaxed);
        convert_response(&responses[i.min(responses.len() - 1)])
    })
    .await;
    let config = config(&server, text(&case["endpoint"]));
    let storage = Storage::new(&config, client(), &Env::default()).unwrap();

    let mut headers = HeaderMap::new();
    for (name, value) in case["request"].as_object().into_iter().flatten() {
        let name: HeaderName = name.parse().unwrap();
        headers.insert(name, text(value).parse().unwrap());
    }

    let mut actual = json!({"status": 0, "headers": {}, "body": "", "error": ""});
    let [container, key] = ["container", "key"].map(|name| text(&case[name]));
    match storage
        .get_object(&Context::default(), &headers, container, key, "")
        .await
    {
        Err(err) => actual["error"] = err.to_string().replace(server.url(), "SERVER").into(),
        Ok(object) => {
            actual["status"] = object.status.as_u16().into();
            actual["headers"] = object
                .headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_str().unwrap().into()))
                .collect::<serde_json::Map<_, _>>()
                .into();
            if object.body.is_some() {
                let body = String::from_utf8(read_all(object).await.unwrap()).unwrap();
                actual["body"] = body.replace(server.url(), "SERVER").into();
            }
        }
    }

    let sent = |url: &str, range: &str, version: &str| json!([url, range, version]);
    actual["requests"] = server
        .take_requests()
        .iter()
        .map(|req| {
            let get = |name| {
                let value = req.headers().get(name);
                value.map_or("", |value| value.to_str().unwrap())
            };
            assert!(get("authorization").starts_with("SharedKey testaccount:"));
            sent(
                &req.uri().to_string(),
                get("x-ms-range"),
                get("x-ms-version"),
            )
        })
        .collect();

    let mut expected = json!({
        "status": case["status"], "headers": case["headers"], "body": case["body"],
        "error": case["error"],
    });
    expected["requests"] = case["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|req| {
            let get = |name| req["headers"].get(name).map_or("", text);
            sent(text(&req["url"]), get("x-ms-range"), get("x-ms-version"))
        })
        .collect();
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
        // Go sends such a key, see `dot_key_is_not_sent` in `reader.rs`.
        if matches!(text(&case["key"]), "." | "..") {
            continue;
        }
        failures.extend(replay(case).await);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[tokio::test]
async fn same_errors_as_go() {
    let data: Value = serde_json::from_str(include_str!("../testdata/go.json")).unwrap();
    let server = Server::start(|_| response(200, "")).await;

    let mut invalid_key = config(&server, "");
    invalid_key.key = "?".to_owned();
    let err = Storage::new(&invalid_key, client(), &Env::default()).err();
    assert_eq!(err.unwrap().to_string(), data["errors"]["key"]);

    let mut no_key = config(&server, "");
    no_key.key = String::new();
    let env = Env::from_pairs([("AZURE_TOKEN_CREDENTIALS", "EnvironmentCredential")]);
    let storage = Storage::new(&no_key, client(), &env).unwrap();
    let res = storage
        .get_object(
            &Context::default(),
            &HeaderMap::new(),
            "container",
            "object",
            "",
        )
        .await;
    assert_eq!(res.err().unwrap().to_string(), data["errors"]["plain http"]);
    assert!(server.take_requests().is_empty());
}
