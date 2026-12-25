use std::borrow::Cow;
use std::collections::BTreeMap;

use http::Request;
use imgproxy_errorreport_common::{
    self as common, Frame, GOARCH, GOOS, Report, error_chain, frames, hostname,
};
use sentry::Level;
use sentry::protocol::{
    ClientSdkInfo, ClientSdkPackage, Context, DeviceContext, Event, Exception, Mechanism,
    OsContext, Request as SentryRequest, SpanId, Stacktrace, TraceContext, TraceId,
};

use crate::Config;

const SDK_VERSION: &str = "0.50.1";
pub(crate) const USER_AGENT: &str = "sentry.go/0.50.1";

/// Stacks of native code. Sentry has no platform for Rust.
const PLATFORM: &str = "native";

const FILTERED: &str = "[Filtered]";

/// What the Go SDK filters from headers and query parameters by default: its
/// common terms and those it adds without `SendDefaultPII`.
const SENSITIVE_TERMS: [&str; 22] = [
    "auth",
    "bearer",
    "credentials",
    "csrf",
    "identity",
    "jwt",
    "key",
    "passwd",
    "password",
    "pwd",
    "saml",
    "secret",
    "session",
    "sid",
    "sso",
    "token",
    "xsrf",
    "forwarded",
    "-ip",
    "remote-",
    "via",
    "-user",
];

fn is_sensitive(key: &str) -> bool {
    let key = key.to_lowercase();
    SENSITIVE_TERMS.iter().any(|term| key.contains(term))
}

/// Makes the event that the Go SDK sends for an error.
pub(crate) struct EventBuilder {
    release: String,
    environment: String,
    server_name: String,
    sdk: ClientSdkInfo,
    /// Go keeps one trace for all events of the reporter.
    trace: TraceContext,
}

impl EventBuilder {
    pub(crate) fn new(config: &Config) -> Self {
        Self {
            release: config.release.clone(),
            environment: config.environment.clone(),
            server_name: hostname(),
            sdk: ClientSdkInfo {
                name: "sentry.go".to_owned(),
                version: SDK_VERSION.to_owned(),
                integrations: Vec::new(),
                packages: vec![ClientSdkPackage {
                    name: "sentry-go".to_owned(),
                    version: SDK_VERSION.to_owned(),
                }],
            },
            trace: TraceContext {
                trace_id: TraceId::default(),
                span_id: SpanId::default(),
                ..TraceContext::default()
            },
        }
    }

    pub(crate) fn build(&self, report: &Report) -> Event<'static> {
        let mut contexts = BTreeMap::from([
            (
                "device".to_owned(),
                Context::from(DeviceContext {
                    arch: Some(GOARCH.to_owned()),
                    other: num_cpu(),
                    ..DeviceContext::default()
                }),
            ),
            (
                "os".to_owned(),
                Context::from(OsContext {
                    name: Some(GOOS.to_owned()),
                    ..OsContext::default()
                }),
            ),
            ("trace".to_owned(), Context::from(self.trace.clone())),
        ]);

        // Go tells a missing map from an empty one; the parent never passes a
        // missing one.
        if !report.meta.is_empty() {
            contexts.insert(
                "Processing context".to_owned(),
                Context::Other(report.meta_json().into_iter().collect()),
            );
        }

        Event {
            level: Level::Error,
            platform: PLATFORM.into(),
            server_name: Some(self.server_name.clone().into()),
            release: Some(self.release.clone().into()),
            environment: Some(self.environment.clone().into()),
            sdk: Some(Cow::Owned(self.sdk.clone())),
            request: report.req.as_deref().map(request),
            contexts,
            exception: exceptions(report).into(),
            ..Event::default()
        }
    }
}

fn num_cpu() -> BTreeMap<String, serde_json::Value> {
    std::thread::available_parallelism()
        .map(|n| BTreeMap::from([("num_cpu".to_owned(), n.get().into())]))
        .unwrap_or_default()
}

/// The innermost error comes first. Only the outermost one has a stack.
fn exceptions(report: &Report) -> Vec<Exception> {
    let chain = error_chain(&report.err);
    let chained = chain.len() > 1;

    let mut exceptions: Vec<_> = chain
        .into_iter()
        .enumerate()
        .map(|(i, cause)| Exception {
            ty: cause.type_name,
            value: Some(cause.message),
            stacktrace: (i == 0).then(|| stacktrace(&frames(&report.err))),
            mechanism: chained.then(|| Mechanism {
                ty: if i == 0 { "generic" } else { "chained" }.to_owned(),
                ..Mechanism::default()
            }),
            ..Exception::default()
        })
        .collect();

    exceptions.reverse();
    exceptions
}

/// The outermost call comes first.
fn stacktrace(frames: &[Frame]) -> Stacktrace {
    Stacktrace {
        frames: frames.iter().rev().map(frame).collect(),
        ..Stacktrace::default()
    }
}

fn frame(frame: &Frame) -> sentry::protocol::Frame {
    let (module, function) = frame.split_function();
    let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let absolute = frame.file.starts_with('/');

    sentry::protocol::Frame {
        function: some(function),
        module: some(module),
        filename: match frame.file.as_str() {
            "" => some("unknown"),
            file if !absolute => some(file),
            _ => None,
        },
        abs_path: some(&frame.file).filter(|_| absolute),
        lineno: (frame.line > 0).then(|| frame.line.into()),
        in_app: Some(!frame.is_std()),
        ..sentry::protocol::Frame::default()
    }
}

fn request(req: &Request<()>) -> SentryRequest {
    let host = common::host(req);
    let headers = common::headers(req);

    let https = req.uri().scheme_str() == Some("https")
        || headers
            .get("X-Forwarded-Proto")
            .and_then(|values| values.first())
            .is_some_and(|proto| proto == "https");
    let scheme = if https { "https" } else { "http" };

    let headers = headers
        .into_iter()
        .filter(|(name, _)| name != "Cookie")
        .map(|(name, values)| (name, values.join(",")))
        .chain([("Host".to_owned(), host.clone().into_owned())])
        .map(|(name, value)| {
            let value = if is_sensitive(&name) {
                FILTERED.to_owned()
            } else {
                value
            };
            (name, value)
        })
        .collect();

    SentryRequest {
        url: format!("{scheme}://{host}{}", common::decoded_path(req))
            .parse()
            .ok(),
        method: Some(req.method().to_string()),
        query_string: req.uri().query().map(query).filter(|q| !q.is_empty()),
        headers,
        ..SentryRequest::default()
    }
}

fn query(raw: &str) -> String {
    let (mut values, _) = common::parse_query(raw);

    for (key, values) in &mut values {
        if is_sensitive(key) {
            *values = vec![FILTERED.to_owned()];
        }
    }
    common::encode_query(&values).replace("%5BFiltered%5D", FILTERED)
}
