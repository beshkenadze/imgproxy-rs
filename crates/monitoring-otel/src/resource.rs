use imgproxy_env::Env;
use opentelemetry::KeyValue;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::resource::{ResourceDetector, TelemetryResourceDetector};

use crate::url::path_unescape;
use crate::{aws, warn};

const DEFAULT_SERVICE_NAME: &str = "imgproxy";
const SCHEMA_URL: &str = "https://opentelemetry.io/schemas/1.45.0";

/// Describes this imgproxy to the collector. For equal keys, the last one wins.
pub(crate) async fn new(env: &Env) -> Resource {
    let mut attrs = aws::detect(env).await;

    attrs.extend(from_env(
        env.get("OTEL_RESOURCE_ATTRIBUTES").unwrap_or("").trim(),
    ));
    // Go sets the variable to "imgproxy" if it is empty, so `service.name` in
    // OTEL_RESOURCE_ATTRIBUTES never counts.
    let service_name = match env.get("OTEL_SERVICE_NAME") {
        None | Some("") => DEFAULT_SERVICE_NAME,
        Some(name) => name.trim(),
    };
    if !service_name.is_empty() {
        attrs.push(KeyValue::new("service.name", service_name.to_owned()));
    }
    attrs.extend(
        TelemetryResourceDetector
            .detect()
            .iter()
            .map(|(key, value)| KeyValue::new(key.clone(), value.clone())),
    );
    attrs.push(KeyValue::new("service.version", imgproxy_base::VERSION));

    Resource::builder_empty()
        .with_schema_url(attrs, SCHEMA_URL)
        .build()
}

fn from_env(value: &str) -> Vec<KeyValue> {
    if value.is_empty() {
        return Vec::new();
    }

    let mut attrs = Vec::new();
    for pair in value.split(',') {
        let Some((key, value)) = pair.split_once('=') else {
            warn("partial resource: missing value");
            continue;
        };
        let value = value.trim();
        let value = match path_unescape(value) {
            Some(value) => String::from_utf8_lossy(&value).into_owned(),
            None => {
                warn("invalid percent-encoding in resource attribute value");
                value.to_owned()
            }
        };
        attrs.push(KeyValue::new(key.trim().to_owned(), value));
    }
    attrs
}
