use std::collections::BTreeMap;

use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::LANGUAGE;
use crate::config::Config;
use crate::log::{info, warn};
use crate::settings::Settings;
use crate::writer::Transport;

/// Go also describes the features that are not ported.
pub(crate) async fn write(config: &Config, settings: &Settings, transport: &Transport) {
    let agent_error = transport.check().await.err();
    if let Some(err) = &agent_error {
        warn(format_args!(
            "DIAGNOSTICS Unable to reach agent intake: {err}"
        ));
    }

    let tags: BTreeMap<_, _> = settings.tags.iter().map(|(k, v)| (k, v)).collect();
    let info_json = json!({
        "date": OffsetDateTime::now_utc().format(&Rfc3339).unwrap_or_default(),
        "os_name": std::env::consts::OS,
        "version": imgproxy_base::VERSION,
        "lang": LANGUAGE,
        "env": settings.env,
        "service": config.service,
        "agent_url": transport.url,
        "agent_error": agent_error.unwrap_or_default(),
        "sample_rate": settings
            .sample_rate
            .map_or_else(|| "NaN".to_owned(), |rate| format!("{rate:.6}")),
        "sample_rate_limit": if settings.sample_rate.is_some() {
            settings.rate_limit.to_string()
        } else {
            "disabled".to_owned()
        },
        "service_mappings": settings.service_mapping,
        "tags": tags,
        "dd_version": imgproxy_base::VERSION,
        "architecture": std::env::consts::ARCH,
        "global_service": config.service,
    });
    info(format_args!("DATADOG TRACER CONFIGURATION {info_json}"));
}
