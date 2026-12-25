use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use google_cloud_auth::build_errors;
use google_cloud_auth::credentials::{
    self, CacheableResource, Credentials, external_account, impersonated, service_account,
    user_account,
};
use http::{Extensions, HeaderMap, StatusCode};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};
use serde_json::Value;
use tokio::time::{sleep, timeout};

use crate::{error, string};

const TIMEOUT: Duration = Duration::from_secs(60);
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

const FIRST_RETRY_DELAY: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(2)
};

static IMGPROXY_ENV_GCP_SECRET_ID: env::String = env::string("IMGPROXY_ENV_GCP_SECRET_ID");
static IMGPROXY_ENV_GCP_SECRET_VERSION_ID: env::String =
    env::string("IMGPROXY_ENV_GCP_SECRET_VERSION_ID");
static IMGPROXY_ENV_GCP_SECRET_PROJECT_ID: env::String =
    env::string("IMGPROXY_ENV_GCP_SECRET_PROJECT_ID");
static IMGPROXY_ENV_GCP_KEY: env::String = env::string("IMGPROXY_ENV_GCP_KEY");

/// Go uses gRPC; this is the same method over REST.
pub(crate) async fn load_secret(env: &mut Env, endpoint: &str) -> Result<()> {
    const CONTEXT: &str = "can't get Google Cloud Secret Manager secret";

    let secret = string(env, &IMGPROXY_ENV_GCP_SECRET_ID)?;
    let mut version = string(env, &IMGPROXY_ENV_GCP_SECRET_VERSION_ID)?;
    let project = string(env, &IMGPROXY_ENV_GCP_SECRET_PROJECT_ID)?;
    let key = string(env, &IMGPROXY_ENV_GCP_KEY)?;

    if secret.is_empty() {
        return Ok(());
    }
    if version.is_empty() {
        "latest".clone_into(&mut version);
    }

    let new_client = || {
        let credentials = credentials(env, &key)?;
        let client = reqwest::Client::builder().build()?;
        Ok((credentials, client))
    };
    let (credentials, client) = new_client()
        .map_err(|err: Error| err.with_prefix("can't create Google Cloud Secret Manager client"))?;

    let url =
        format!("{endpoint}/v1/projects/{project}/secrets/{secret}/versions/{version}:access");
    let answer = timeout(TIMEOUT, access(&client, &credentials, &url))
        .await
        .map_err(|_| Error::text(format!("{CONTEXT}: context deadline exceeded")))?
        .map_err(|err| err.with_prefix(CONTEXT))?;

    let Some(payload) = answer.get("payload").filter(|payload| !payload.is_null()) else {
        return Err(Error::text(format!("{CONTEXT}: payload is empty")));
    };

    let data = BASE64_STANDARD
        .decode(payload["data"].as_str().unwrap_or_default())
        .map_err(|err| error(&err).with_prefix(CONTEXT))?;
    if data.is_empty() {
        return Ok(());
    }
    env::unmarshal_env(&String::from_utf8_lossy(&data), "GCP Secret Manager", env)
}

/// The key of imgproxy, otherwise the application default credentials.
fn credentials(env: &Env, key: &str) -> Result<Credentials> {
    if !key.is_empty() {
        let key: Value = serde_json::from_str(key).map_err(Error::new)?;
        if key["type"] != "service_account" {
            return Err(Error::text(format!(
                "credentials: expected type \"service_account\", found {}",
                key["type"]
            )));
        }
        return from_json(key);
    }

    // The library would look for this variable in the process environment.
    if let Some(path) = env
        .get("GOOGLE_APPLICATION_CREDENTIALS")
        .filter(|path| !path.is_empty())
    {
        let key = std::fs::read_to_string(path)
            .map_err(|err| Error::from(err).with_prefix(format!("open {path}")))?;
        return from_json(serde_json::from_str(&key).map_err(Error::new)?);
    }

    credentials::Builder::default()
        .with_scopes([SCOPE])
        .build()
        .map_err(build_error)
}

/// The library signs the token of a service account itself, as Go does for this
/// service, so `token_uri` is not used.
fn from_json(key: Value) -> Result<Credentials> {
    let credentials = match key["type"].as_str().unwrap_or_default() {
        "service_account" => service_account::Builder::new(key)
            .with_access_specifier(service_account::AccessSpecifier::from_scopes([SCOPE]))
            .build(),
        "authorized_user" => user_account::Builder::new(key).with_scopes([SCOPE]).build(),
        "external_account" => external_account::Builder::new(key)
            .with_scopes([SCOPE])
            .build(),
        "impersonated_service_account" => {
            impersonated::Builder::new(key).with_scopes([SCOPE]).build()
        }
        other => {
            return Err(Error::text(format!(
                "credentials: unsupported filetype {other:?}"
            )));
        }
    };
    credentials.map_err(build_error)
}

fn build_error(err: build_errors::Error) -> Error {
    error(&err).with_prefix("credentials")
}

async fn access(client: &reqwest::Client, credentials: &Credentials, url: &str) -> Result<Value> {
    let mut delay = FIRST_RETRY_DELAY;

    loop {
        let headers = auth_headers(credentials).await?;

        match client.get(url).headers(headers).send().await {
            Ok(response) => match response.status() {
                StatusCode::OK => return response.json().await.map_err(|err| error(&err)),
                // The gRPC codes that Go retries.
                StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS => {}
                status => {
                    let body = response.text().await.unwrap_or_default();
                    return Err(api_error(status, &body));
                }
            },
            Err(err) if err.is_connect() => {}
            Err(err) => return Err(error(&err)),
        }

        sleep(delay).await;
        delay = (delay * 2).min(TIMEOUT);
    }
}

async fn auth_headers(credentials: &Credentials) -> Result<HeaderMap> {
    match credentials
        .headers(Extensions::new())
        .await
        .map_err(|err| error(&err).with_prefix("credentials"))?
    {
        CacheableResource::New { data, .. } => Ok(data),
        CacheableResource::NotModified => Ok(HeaderMap::new()),
    }
}

fn api_error(status: StatusCode, body: &str) -> Error {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|body| Some(body["error"]["message"].as_str()?.to_owned()))
        .unwrap_or_else(|| body.to_owned());
    Error::text(format!("{status}: {message}"))
}
