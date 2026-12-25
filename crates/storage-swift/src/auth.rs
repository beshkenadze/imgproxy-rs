use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::Config;
use crate::error::Error;

/// A key of this length is probably an API key and not a password.
const API_KEY_LEN: usize = 32;

const STORAGE: &str = "object-store";

pub(crate) struct Session {
    pub(crate) storage_url: String,
    pub(crate) token: String,
    pub(crate) expires: Option<OffsetDateTime>,
}

/// A version of the authentication.
pub(crate) enum Auth {
    V1,
    V2 {
        uses_api_key: bool,
        /// The form of the request worked and does not change any more.
        is_form_known: bool,
        is_first: bool,
    },
    V3,
}

impl Auth {
    pub(crate) fn new(config: &Config) -> Result<Self, Error> {
        let version = match config.auth_version {
            0 => (1..=3)
                .rev()
                .find(|version| config.auth_url.contains(&format!("v{version}")))
                .ok_or_else(|| {
                    Error::new(500, "Can't find AuthVersion in AuthUrl - set explicitly")
                })?,
            version => version,
        };

        match version {
            1 => Ok(Self::V1),
            2 => Ok(Self::V2 {
                uses_api_key: config.api_key.len() >= API_KEY_LEN,
                is_form_known: false,
                is_first: true,
            }),
            3 => Ok(Self::V3),
            _ => Err(Error::new(
                500,
                format!("Auth Version {version} not supported"),
            )),
        }
    }

    pub(crate) fn request(&mut self, client: &Client, config: &Config) -> RequestBuilder {
        let post = |path: &str, body: Value| {
            let url = &config.auth_url;
            let url = url.strip_suffix('/').unwrap_or(url);
            client
                .post(format!("{url}/{path}"))
                .header("content-type", "application/json")
                .body(body.to_string())
        };

        match self {
            Self::V1 => client
                .get(&config.auth_url)
                .header("x-auth-key", &config.api_key)
                .header("x-auth-user", &config.username),
            Self::V2 {
                uses_api_key,
                is_form_known,
                is_first,
            } => {
                // The other form after a failure.
                if !*is_first && !*is_form_known {
                    *uses_api_key = !*uses_api_key;
                }
                *is_first = false;
                post("tokens", v2_body(config, *uses_api_key))
            }
            Self::V3 => post("auth/tokens", v3_body(config)),
        }
    }

    pub(crate) async fn session(&mut self, response: Response) -> Result<Session, Error> {
        let header = |name| {
            let value = response.headers().get(name);
            let value = value.and_then(|value| value.to_str().ok());
            value.unwrap_or_default().to_owned()
        };

        match self {
            Self::V1 => Ok(Session {
                storage_url: header("x-storage-url"),
                token: header("x-auth-token"),
                expires: None,
            }),
            Self::V2 { is_form_known, .. } => {
                let body = read_json(response).await?;
                *is_form_known = true;

                let access = field(&body, "access");
                let token = field(access, "token");
                let endpoint = endpoints(field(access, "serviceCatalog")).next();

                Ok(Session {
                    storage_url: text(endpoint.map_or(&Value::Null, |e| field(e, "publicUrl"))),
                    token: text(field(token, "id")),
                    expires: parse_time(field(token, "expires")),
                })
            }
            Self::V3 => {
                let id = header("x-subject-token");
                let body = read_json(response).await?;

                let token = field(&body, "token");
                let endpoint = endpoints(field(token, "catalog"))
                    .find(|endpoint| field(endpoint, "interface") == "public");

                Ok(Session {
                    storage_url: text(endpoint.map_or(&Value::Null, |e| field(e, "url"))),
                    token: id,
                    expires: parse_time(field(token, "expires_at")),
                })
            }
        }
    }
}

fn v2_body(config: &Config, uses_api_key: bool) -> Value {
    let (name, secret) = if uses_api_key {
        ("RAX-KSKEY:apiKeyCredentials", "apiKey")
    } else {
        ("passwordCredentials", "password")
    };

    let mut auth = json!({ name: {"username": config.username, secret: config.api_key} });
    if !config.tenant.is_empty() {
        auth["tenantName"] = json!(config.tenant);
    }
    json!({ "auth": auth })
}

fn v3_body(config: &Config) -> Value {
    let mut auth = if config.username.is_empty() {
        json!({"identity": {"methods": ["token"], "token": {"id": config.api_key}}})
    } else {
        let mut user = json!({"name": config.username});
        if !config.api_key.is_empty() {
            user["password"] = json!(config.api_key);
        }
        if !config.domain.is_empty() {
            user["domain"] = json!({"name": config.domain});
        }
        json!({"identity": {"methods": ["password"], "password": {"user": user}}})
    };

    if !config.tenant.is_empty() {
        let domain = match config.domain.as_str() {
            "" => "Default",
            domain => domain,
        };
        auth["scope"] = json!({
            "project": {"name": config.tenant, "domain": {"name": domain}}
        });
    }
    json!({ "auth": auth })
}

async fn read_json(response: Response) -> Result<Value, Error> {
    serde_json::from_slice(&response.bytes().await?).map_err(|err| Error::new(0, err.to_string()))
}

/// The names of the fields do not depend on the case, as in the Go decoder.
fn field<'v>(value: &'v Value, name: &str) -> &'v Value {
    value
        .as_object()
        .and_then(|fields| {
            fields
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
        })
        .map_or(&Value::Null, |(_, value)| value)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn endpoints(catalog: &Value) -> impl Iterator<Item = &Value> {
    items(catalog)
        .iter()
        .filter(|service| field(service, "type") == STORAGE)
        .flat_map(|service| items(field(service, "endpoints")))
}

/// `None` stands for a token without an end.
fn parse_time(value: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()
}
