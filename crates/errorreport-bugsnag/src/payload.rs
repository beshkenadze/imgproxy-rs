use http::Request;
use imgproxy_errorreport_common::{self as common, Frame, GOOS, Report, error_chain, frames};
use serde_json::{Map, Value, json};

use crate::Config;

pub(crate) const VERSION: &str = "4";

const FILTERED: &str = "[FILTERED]";

/// The default `ParamsFilters` of the Go SDK.
const PARAMS_FILTERS: [&str; 5] = [
    "password",
    "secret",
    "authorization",
    "cookie",
    "access_token",
];

fn is_filtered(key: &str) -> bool {
    let key = key.to_lowercase();
    PARAMS_FILTERS.iter().any(|filter| key.contains(filter))
}

/// Makes the payload that the Go SDK sends for an error.
pub(crate) struct PayloadBuilder {
    key: String,
    stage: String,
    hostname: String,
}

impl PayloadBuilder {
    pub(crate) fn new(config: &Config) -> Self {
        Self {
            key: config.key.clone(),
            stage: config.stage.clone(),
            hostname: common::hostname(),
        }
    }

    pub(crate) fn build(&self, report: &Report) -> Value {
        // The Go SDK also sends the version of Go in `device.runtimeVersions`.
        let mut event = json!({
            "app": {"releaseStage": self.stage},
            "device": {"hostname": self.hostname, "osName": GOOS},
            "exceptions": exceptions(report),
            "payloadVersion": VERSION,
            "severity": "warning",
            "severityReason": {"type": "handledError"},
            "unhandled": false,
        });

        let mut metadata = Map::new();
        if !report.meta.is_empty() {
            metadata.insert(
                "Processing Context".to_owned(),
                sanitize(Value::Object(report.meta_json())),
            );
        }

        if let Some(req) = report.req.as_deref() {
            let (params, _) = common::parse_query(req.uri().query().unwrap_or_default());
            metadata.insert("request".to_owned(), sanitize(json!({ "params": params })));

            event["context"] = common::decoded_path(req).into();
            event["request"] = request(req);
            event["user"] = user(req);
        }
        event["metaData"] = metadata.into();

        json!({
            "apiKey": self.key,
            "events": [event],
            "notifier": {
                "name": "Bugsnag Go",
                "url": "https://github.com/bugsnag/bugsnag-go",
                "version": "2.6.4",
            },
        })
    }
}

/// The outermost error comes first. Only this one has a stack.
fn exceptions(report: &Report) -> Vec<Value> {
    error_chain(&report.err)
        .into_iter()
        .enumerate()
        .map(|(i, cause)| {
            let stack = if i == 0 {
                frames(&report.err).iter().map(frame).collect()
            } else {
                Vec::new()
            };
            json!({
                "errorClass": cause.type_name,
                "message": cause.message,
                "stacktrace": stack,
            })
        })
        .collect()
}

fn frame(frame: &Frame) -> Value {
    json!({
        "method": frame.split_function().1,
        "file": frame.file,
        "lineNumber": frame.line,
    })
}

/// Go leaves out an empty address, here and in `clientIp`, and an empty `referer`.
fn user(req: &Request<()>) -> Value {
    let addr = common::remote_addr(req).unwrap_or_default();
    match addr.rsplit_once(':').map_or(addr, |(ip, _)| ip) {
        "" => json!({}),
        ip => json!({ "id": ip }),
    }
}

fn request(req: &Request<()>) -> Value {
    let headers = common::headers(req);

    let mut request = json!({
        "httpMethod": req.method().as_str(),
        "url": url(req),
    });
    if let Some(addr) = common::remote_addr(req).filter(|addr| !addr.is_empty()) {
        request["clientIp"] = addr.into();
    }
    if let Some(referer) = headers
        .get("Referer")
        .and_then(|values| values.first())
        .filter(|referer| !referer.is_empty())
    {
        request["referer"] = referer.as_str().into();
    }

    let headers: Map<_, _> = headers
        .into_iter()
        .map(|(name, values)| {
            let value = if is_filtered(&name) {
                FILTERED.to_owned()
            } else {
                values.join(",")
            };
            (name, value.into())
        })
        .collect();
    if !headers.is_empty() {
        request["headers"] = headers.into();
    }

    request
}

/// The query is rebuilt, sorted, only if something in it is filtered.
///
/// Go writes `https` if the connection to imgproxy has TLS, which it never has.
pub(crate) fn url(req: &Request<()>) -> String {
    let host = common::host(req);
    let raw_query = req.uri().query().unwrap_or_default();
    let (mut values, valid) = common::parse_query(raw_query);

    if !valid {
        return format!("http://{host}{}?{raw_query}", req.uri().path());
    }

    let mut changed = false;
    for (_, values) in values.iter_mut().filter(|(key, _)| is_filtered(key)) {
        values.fill(FILTERED.to_owned());
        changed = true;
    }

    let query = if changed {
        common::encode_query(&values).replace("%5BFILTERED%5D", FILTERED)
    } else {
        raw_query.to_owned()
    };

    let path = common::escape_path(&common::decoded_path(req));
    let separator = if query.is_empty() { "" } else { "?" };
    format!("http://{host}{path}{separator}{query}")
}

/// Hides the values of the filtered keys, at any depth.
fn sanitize(value: Value) -> Value {
    match value {
        Value::Object(map) => map
            .into_iter()
            .map(|(key, value)| {
                let value = if is_filtered(&key) {
                    FILTERED.into()
                } else {
                    sanitize(value)
                };
                (key, value)
            })
            .collect(),
        Value::Array(values) => values.into_iter().map(sanitize).collect(),
        Value::Null => "<nil>".into(),
        value => value,
    }
}
