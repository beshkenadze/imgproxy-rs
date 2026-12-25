//! Replays `testdata/go.json` and compares the answers with the ones of the Go
//! storage. `testdata/generate/main.go` writes the file.

use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use http::{HeaderMap, HeaderName, Request, Response};
use imgproxy_storage::{Context, Reader};
use imgproxy_storage_swift::{Config, Storage};
use imgproxy_storage_testsuite::{Server, read_all, response};
use serde_json::{Value, json};

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn convert_response(res: &Value, url: &str) -> Response<Bytes> {
    let body = text(&res["body"]).replace("SERVER", url);
    let mut out = response(res["status"].as_u64().unwrap() as u16, body);
    for (name, value) in res["headers"].as_object().unwrap() {
        let name: HeaderName = name.parse().unwrap();
        let value = text(value).replace("SERVER", url);
        out.headers_mut().insert(name, value.parse().unwrap());
    }
    out
}

/// Bodies are compared as JSON: the order of the fields differs.
fn convert_request(method: &str, url: &str, headers: Value, body: &str) -> Value {
    let body: Value = serde_json::from_str(body).unwrap_or_else(|_| body.into());
    json!([method, url, headers, body])
}

fn sent_request(req: &Request<Bytes>) -> Value {
    let headers: serde_json::Map<_, _> = req
        .headers()
        .iter()
        // Not recorded, except the last one, which has the port of the server.
        .filter(|(name, _)| {
            !["host", "accept", "content-length", "referer"].contains(&name.as_str())
        })
        .map(|(name, value)| (name.to_string(), value.to_str().unwrap().into()))
        .collect();
    let body = std::str::from_utf8(req.body()).unwrap();
    convert_request(
        req.method().as_str(),
        &req.uri().to_string(),
        headers.into(),
        body,
    )
}

fn recorded_requests(requests: &Value) -> Vec<Value> {
    requests
        .as_array()
        .unwrap()
        .iter()
        .map(|req| {
            let mut headers = req["headers"].clone();
            headers.as_object_mut().unwrap().remove("referer");
            convert_request(
                text(&req["method"]),
                text(&req["url"]),
                headers,
                text(&req["body"]),
            )
        })
        .collect()
}

async fn replay(case: &Value) -> Option<String> {
    let scripts = ["auth", "responses"].map(|name| case[name].as_array().unwrap().clone());
    let counts = [AtomicUsize::new(0), AtomicUsize::new(0)];
    let server = Server::start(move |req| {
        let i = usize::from(!req.uri().path().starts_with("/auth"));
        let count = counts[i].fetch_add(1, Ordering::Relaxed);
        let url = format!("http://{}", req.headers()["host"].to_str().unwrap());
        convert_response(&scripts[i][count.min(scripts[i].len() - 1)], &url)
    })
    .await;

    let field = |name: &str| text(&case[name]).to_owned();
    let config = Config {
        auth_url: format!("{}{}", server.url(), field("auth_path")),
        auth_version: case["version"].as_i64().unwrap(),
        username: match text(&case["username"]) {
            "-" => String::new(),
            _ => "user".to_owned(),
        },
        api_key: field("api_key"),
        domain: field("domain"),
        tenant: field("tenant"),
        ..Config::default()
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let mut actual = json!({
        "new_error": "", "status": 0, "headers": {}, "body": "", "error": "",
    });
    match Storage::new(&config, client).await {
        Err(err) => actual["new_error"] = err.to_string().into(),
        Ok(storage) => {
            let mut headers = HeaderMap::new();
            for (name, value) in case["request"].as_object().into_iter().flatten() {
                let name: HeaderName = name.parse().unwrap();
                headers.insert(name, text(value).parse().unwrap());
            }

            let [container, key] = ["container", "key"].map(|name| text(&case[name]));
            match storage
                .get_object(&Context::default(), &headers, container, key, "")
                .await
            {
                Err(err) => actual["error"] = err.to_string().into(),
                Ok(object) => {
                    actual["status"] = object.status.as_u16().into();
                    actual["headers"] = object
                        .headers
                        .iter()
                        .filter(|(name, _)| *name != "date")
                        .map(|(name, value)| (name.to_string(), value.to_str().unwrap().into()))
                        .collect::<serde_json::Map<_, _>>()
                        .into();
                    if object.body.is_some() {
                        let body = read_all(object).await.unwrap();
                        actual["body"] = String::from_utf8(body).unwrap().into();
                    }
                }
            }
        }
    }

    let mut expected = json!({});
    for name in ["new_error", "status", "headers", "body", "error"] {
        expected[name] = case[name].clone();
    }
    // The text of the JSON parser differs.
    if text(&case["name"]) == "v2 not json" {
        for value in [&mut actual, &mut expected] {
            let error = text(&value["new_error"]);
            value["new_error"] = error[.."swift authentication failed: ".len()].into();
        }
    }

    let (auth, storage): (Vec<_>, Vec<_>) = server
        .take_requests()
        .iter()
        .map(sent_request)
        .partition(|req| text(&req[1]).starts_with("/auth"));
    actual["requests"] = json!([auth, storage]);
    expected["requests"] = json!([
        recorded_requests(&case["auth_requests"]),
        recorded_requests(&case["requests"]),
    ]);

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
