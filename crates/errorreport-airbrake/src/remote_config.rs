//! The remote configuration of `gobrake`. Its settings for performance data are
//! left out: imgproxy sends none. `gobrake` also reads there whether error
//! notifications are enabled, but does not check it for the notices of imgproxy.

use std::sync::Arc;
use std::time::Duration;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::GOOS;
use reqwest::Url;
use serde_json::Value;

use crate::notice::{LANGUAGE, NOTIFIER_NAME, NOTIFIER_VERSION};
use crate::notifier::Notifier;

const DEFAULT_INTERVAL: Duration = Duration::from_secs(10 * 60);
const API_VERSION: &str = "2020-06-18";

/// What the answers said so far: a field that is missing in the next answer
/// keeps its value.
#[derive(Debug, Default, PartialEq)]
struct RemoteConfig {
    route: String,
    interval: Option<Duration>,
    error_host: String,
}

impl RemoteConfig {
    fn update(&mut self, answer: &Value) {
        if let Some(route) = answer["config_route"].as_str() {
            route.clone_into(&mut self.route);
        }
        if let Some(seconds) = answer["poll_sec"].as_i64() {
            self.interval = u64::try_from(seconds)
                .ok()
                .filter(|seconds| *seconds > 0)
                .map(Duration::from_secs);
        }
        if let Some(settings) = answer["settings"].as_array() {
            self.error_host = settings
                .iter()
                .find(|setting| setting["name"] == "errors")
                .and_then(|setting| setting["endpoint"].as_str())
                .unwrap_or_default()
                .to_owned();
        }
    }
}

/// Asks for the configuration until the runtime ends.
pub(crate) async fn poll(notifier: Arc<Notifier>) {
    let mut config = RemoteConfig::default();

    loop {
        match fetch(&notifier, &config.route).await {
            Ok(answer) => {
                config.update(&answer);
                if !config.error_host.is_empty() {
                    notifier.set_host(&config.error_host);
                }
            }
            Err(err) => tracing::warn!(source = "airbrake", "fetchConfig failed: {err}"),
        }

        tokio::time::sleep(config.interval.unwrap_or(DEFAULT_INTERVAL)).await;
    }
}

async fn fetch(notifier: &Notifier, route: &str) -> Result<Value> {
    let host = notifier.remote_config_host.trim_end_matches('/');
    let url = if route.is_empty() {
        format!(
            "{host}/{API_VERSION}/config/{}/config.json",
            notifier.project_id
        )
    } else {
        format!("{host}/{route}")
    };

    let mut url = Url::parse(&url).map_err(Error::new)?;
    url.query_pairs_mut()
        .append_pair("language", LANGUAGE)
        .append_pair("notifier_name", NOTIFIER_NAME)
        .append_pair("notifier_version", NOTIFIER_VERSION)
        .append_pair("os", GOOS);

    let response = notifier.client.get(url).send().await.map_err(Error::new)?;
    let status = response.status().as_u16();
    let body = response.text().await.map_err(Error::new)?;

    match status {
        200 => serde_json::from_str(&body)
            .map_err(|err| Error::text(format!("parseConfig failed: {err}"))),
        403 | 404 => Err(Error::text(body)),
        _ => Err(Error::text(format!("unhandled status ({status}): {body}"))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn update_keeps_what_the_answer_leaves_out() {
        let mut config = RemoteConfig::default();
        config.update(&json!({
            "poll_sec": 60,
            "config_route": "a/b.json",
            "settings": [
                {"name": "apm", "enabled": true, "endpoint": "http://apm"},
                {"name": "errors", "enabled": false, "endpoint": "http://errors"},
            ],
        }));
        let full = RemoteConfig {
            route: "a/b.json".to_owned(),
            interval: Some(Duration::from_secs(60)),
            error_host: "http://errors".to_owned(),
        };
        assert_eq!(config, full);

        config.update(&json!({}));
        assert_eq!(config, full);

        config.update(&json!({"poll_sec": 0, "settings": [{"name": "errors", "endpoint": null}]}));
        assert_eq!(config.interval, None);
        assert_eq!(config.error_host, "");
    }
}
