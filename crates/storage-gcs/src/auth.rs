use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeyPair;
use aws_lc_rs::signature::RSA_PKCS1_SHA256;
use base64::alphabet::URL_SAFE;
use base64::engine::general_purpose::{GeneralPurpose, NO_PAD};
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use base64::{DecodeError, Engine};
use google_cloud_auth::credentials::{
    self, CacheableResource, Credentials, external_account, impersonated, user_account,
};
use http::header::AUTHORIZATION;
use http::{Extensions, HeaderMap, HeaderValue};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use rustls_pki_types::PrivateKeyDer;
use rustls_pki_types::pem::PemObject;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::error::Failure;

const SERVICE_ACCOUNT: &str = "service_account";
const DEFAULT_UNIVERSE: &str = "googleapis.com";
const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

const ASSERTION_LIFETIME: u64 = 3600;
/// The clocks can differ a little.
const ASSERTION_SKEW: u64 = 10;
/// A token is replaced so long before its end.
const EARLY_REFRESH: Duration = Duration::from_secs(225);

/// Of the whole exchange, with the body.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);
/// Go cuts a longer answer, which is then not valid JSON.
const MAX_ANSWER_SIZE: usize = 1 << 20;

/// Go `base64.RawURLEncoding`.
const RAW_URL: GeneralPurpose =
    GeneralPurpose::new(&URL_SAFE, NO_PAD.with_decode_allow_trailing_bits(true));

/// Adds the headers that authenticate a request.
pub(crate) enum Auth {
    None,
    ServiceAccount(Arc<ServiceAccount>),
    /// The other types of the default credentials.
    Default(Credentials),
}

impl Auth {
    /// `key` is the JSON key of a service account. Without it the default
    /// credentials are used.
    pub(crate) fn new(key: &str, scope: &str, env: &Env) -> Result<Self> {
        if !key.is_empty() {
            let key = parse_key(key)?;
            let kind = key.kind.as_str();
            if kind != SERVICE_ACCOUNT {
                return Err(Error::text(format!(
                    "credential type mismatch: got {kind:?}, expected {SERVICE_ACCOUNT:?}"
                )));
            }
            return Self::service_account(key, scope, env);
        }

        if let Some(path) = env
            .get("GOOGLE_APPLICATION_CREDENTIALS")
            .filter(|path| !path.is_empty())
        {
            return Self::from_file(&std::fs::read_to_string(path)?, scope, env);
        }

        let credentials = credentials::Builder::default()
            .with_scopes([scope])
            .build()?;
        Ok(Self::Default(credentials))
    }

    fn from_file(json: &str, scope: &str, env: &Env) -> Result<Self> {
        let key = parse_key(json)?;
        let config = serde_json::from_str(json)?;
        let quota_project = key.quota_project(env);

        macro_rules! build {
            ($builder:expr) => {{
                let builder = $builder.with_scopes([scope]);
                if quota_project.is_empty() {
                    builder.build()
                } else {
                    builder.with_quota_project_id(quota_project).build()
                }
            }};
        }

        let credentials = match key.kind.as_str() {
            SERVICE_ACCOUNT => return Self::service_account(key, scope, env),
            "authorized_user" => build!(user_account::Builder::new(config)),
            "external_account" => build!(external_account::Builder::new(config)),
            "impersonated_service_account" => build!(impersonated::Builder::new(config)),
            kind @ ("external_account_authorized_user" | "gdch_service_account") => {
                return Err(Error::text(format!(
                    "GOOGLE_APPLICATION_CREDENTIALS: credentials of the type {kind:?} are not \
                     supported by imgproxy-rs"
                )));
            }
            kind => {
                return Err(Error::text(format!(
                    "credentials: unsupported filetype {kind:?}"
                )));
            }
        };
        Ok(Self::Default(credentials?))
    }

    fn service_account(key: Key, scope: &str, env: &Env) -> Result<Self> {
        if key.universe_domain != DEFAULT_UNIVERSE {
            key.parse_private_key()
                .map_err(|err| err.with_prefix("credentials: could not parse key"))?;
        } else if key.client_email.is_empty() {
            return Err(Error::text("auth: email must be provided"));
        } else if key.private_key.is_empty() {
            return Err(Error::text("auth: private key must be provided"));
        }

        Ok(Self::ServiceAccount(Arc::new(ServiceAccount {
            quota_project: key.quota_project(env),
            key,
            scope: scope.to_owned(),
            // A redirect would send the assertion to another server.
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(EXCHANGE_TIMEOUT)
                .build()?,
            cache: Mutex::default(),
        })))
    }

    pub(crate) async fn headers(&self) -> Result<HeaderMap, Failure> {
        match self {
            Self::None => Ok(HeaderMap::new()),
            Self::ServiceAccount(account) => account.headers().await,
            Self::Default(credentials) => match credentials.headers(Extensions::new()).await {
                Ok(CacheableResource::New { data, .. }) => Ok(data),
                // Only an answer to a known tag, and none was given.
                Ok(CacheableResource::NotModified) => Ok(HeaderMap::new()),
                Err(err) if err.is_transient() => Err(Failure::Temporary(Error::new(err))),
                Err(err) => Err(Failure::Permanent(Error::new(err))),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct Key {
    #[serde(rename = "type")]
    kind: String,
    client_email: String,
    private_key_id: String,
    private_key: String,
    token_uri: String,
    universe_domain: String,
    quota_project_id: String,
}

impl Default for Key {
    fn default() -> Self {
        Self {
            kind: String::new(),
            client_email: String::new(),
            private_key_id: String::new(),
            private_key: String::new(),
            token_uri: DEFAULT_TOKEN_URI.to_owned(),
            universe_domain: DEFAULT_UNIVERSE.to_owned(),
            quota_project_id: String::new(),
        }
    }
}

impl Key {
    fn quota_project(&self, env: &Env) -> String {
        env.get("GOOGLE_CLOUD_QUOTA_PROJECT")
            .filter(|project| !project.is_empty())
            .unwrap_or(&self.quota_project_id)
            .to_owned()
    }

    fn parse_private_key(&self) -> Result<KeyPair> {
        let key = PrivateKeyDer::from_pem_slice(self.private_key.as_bytes())
            .map_err(|err| Error::text(format!("failed to parse private key: {err}")))?;
        match &key {
            PrivateKeyDer::Pkcs1(der) => KeyPair::from_der(der.secret_pkcs1_der()),
            key => KeyPair::from_pkcs8(key.secret_der()),
        }
        .map_err(|err| Error::text(format!("failed to parse private key: {err}")))
    }
}

fn parse_key(json: &str) -> Result<Key> {
    let mut key: Key = serde_json::from_str(json)
        .map_err(|err| Error::text(format!("unable to parse credential type: {err}")))?;

    if key.kind.is_empty() {
        return Err(Error::text("missing `type` field in credential"));
    }
    if key.token_uri.is_empty() {
        key.token_uri = DEFAULT_TOKEN_URI.to_owned();
    }
    if key.universe_domain.is_empty() {
        key.universe_domain = DEFAULT_UNIVERSE.to_owned();
    }

    Ok(key)
}

/// Exchanges assertions signed with the key for tokens.
pub(crate) struct ServiceAccount {
    key: Key,
    scope: String,
    quota_project: String,
    /// Go does not send the token requests through the client of the storage.
    client: reqwest::Client,
    cache: Mutex<Cache>,
}

/// Go `cachedTokenProvider`.
#[derive(Default)]
struct Cache {
    token: Option<Token>,
    is_refreshing: bool,
    /// A failed refresh is not repeated while the token is valid.
    has_refresh_failed: bool,
}

#[derive(Clone)]
struct Token {
    value: HeaderValue,
    /// Go sends such a token once and does not keep it.
    is_empty: bool,
    expires: Option<Instant>,
}

impl Token {
    fn is_valid_after(&self, time: Duration) -> bool {
        !self.is_empty
            && self
                .expires
                .is_none_or(|expires| expires > Instant::now() + time)
    }
}

impl ServiceAccount {
    async fn headers(self: &Arc<Self>) -> Result<HeaderMap, Failure> {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, self.token().await?);

        if !self.quota_project.is_empty() {
            let project = HeaderValue::from_str(&self.quota_project)
                .map_err(|err| Failure::Permanent(Error::new(err)))?;
            headers.insert("x-goog-user-project", project);
        }

        Ok(headers)
    }

    async fn token(self: &Arc<Self>) -> Result<HeaderValue, Failure> {
        let universe = &self.key.universe_domain;
        if universe != DEFAULT_UNIVERSE {
            return Err(Failure::text(format!(
                "the configured universe domain ({DEFAULT_UNIVERSE:?}) does not match the \
                 universe domain found in the credentials ({universe:?}). If you haven't \
                 configured the universe domain explicitly, {DEFAULT_UNIVERSE:?} is the default"
            )));
        }

        let mut cache = self.cache.lock().await;

        if let Some(token) = &cache.token
            && token.is_valid_after(Duration::ZERO)
        {
            let token = token.clone();
            if !token.is_valid_after(EARLY_REFRESH)
                && !cache.is_refreshing
                && !cache.has_refresh_failed
            {
                cache.is_refreshing = true;
                tokio::spawn(Arc::clone(self).refresh());
            }
            return Ok(token.value);
        }

        cache.has_refresh_failed = false;
        let token = self.exchange().await?;
        Ok(cache.token.insert(token).value.clone())
    }

    async fn refresh(self: Arc<Self>) {
        let res = self.exchange().await;

        let mut cache = self.cache.lock().await;
        cache.is_refreshing = false;
        match res {
            Ok(token) => cache.token = Some(token),
            Err(_) => cache.has_refresh_failed = true,
        }
    }

    async fn exchange(&self) -> Result<Token, Failure> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            access_token: String,
            #[serde(default)]
            token_type: String,
            id_token: Option<String>,
            #[serde(default)]
            expires_in: i64,
        }

        let assertion = self.assertion().map_err(Failure::Permanent)?;
        // Nothing in these values needs an escape, except the colons.
        let form = format!(
            "assertion={assertion}&grant_type={}",
            GRANT_TYPE.replace(':', "%3A")
        );

        let mut response = self
            .client
            .post(&self.key.token_uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await?;

        let status = response.status();
        let mut body = Vec::new();
        while body.len() < MAX_ANSWER_SIZE
            && let Some(chunk) = response.chunk().await?
        {
            body.extend_from_slice(&chunk);
        }
        body.truncate(MAX_ANSWER_SIZE);

        if !status.is_success() {
            let body = String::from_utf8_lossy(&body);
            return Err(Failure::status(
                match status.as_u16() {
                    // Go repeats the request only after some of the statuses.
                    status @ (408 | 429 | 500 | 503) => status,
                    _ => 400,
                },
                format!(
                    "auth: cannot fetch token: {}\nResponse: {body}",
                    status.as_u16()
                ),
            ));
        }

        let response: Response = serde_json::from_slice(&body)
            .map_err(|err| Failure::text(format!("auth: cannot fetch token: {err}")))?;

        let mut lifetime = u64::try_from(response.expires_in)
            .ok()
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs);
        if let Some(id_token) = response.id_token.filter(|token| !token.is_empty()) {
            let expiry = id_token_expiry(&id_token)
                .map_err(|err| err.with_prefix("auth: error decoding JWT token"))?;
            if let Some(expiry) = expiry {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                lifetime = Some(expiry.saturating_sub(now.unwrap_or_default()));
            }
        }

        let kind = match response.token_type.as_str() {
            "" => "Bearer",
            kind if kind.eq_ignore_ascii_case("bearer") => "Bearer",
            kind => kind,
        };
        let mut value = HeaderValue::from_str(&format!("{kind} {}", response.access_token))
            .map_err(|err| Failure::Permanent(Error::new(err)))?;
        value.set_sensitive(true);

        Ok(Token {
            value,
            is_empty: response.access_token.is_empty(),
            expires: lifetime.and_then(|lifetime| Instant::now().checked_add(lifetime)),
        })
    }

    fn assertion(&self) -> Result<String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            - ASSERTION_SKEW;

        let encode = |value: Value| BASE64_URL_SAFE_NO_PAD.encode(value.to_string());
        let message = format!(
            "{}.{}",
            encode(json!({"alg": "RS256", "typ": "JWT", "kid": self.key.private_key_id})),
            encode(json!({
                "iss": self.key.client_email,
                "scope": self.scope,
                "aud": self.key.token_uri,
                "iat": now,
                "exp": now + ASSERTION_LIFETIME,
            })),
        );

        let key = self.key.parse_private_key()?;
        let mut signature = vec![0; key.public_modulus_len()];
        key.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            message.as_bytes(),
            &mut signature,
        )
        .map_err(|_| Error::text("failed to sign the assertion"))?;

        Ok(format!(
            "{message}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(signature)
        ))
    }
}

/// Go `jwt.DecodeJWS` and `Claims.Expiry`: the time since the epoch.
fn id_token_expiry(token: &str) -> Result<Option<Duration>, Failure> {
    /// All the claims that Go decodes: one of another type is an error.
    #[derive(Deserialize)]
    struct Claims {
        #[serde(rename = "iss")]
        _iss: Option<String>,
        #[serde(rename = "scope")]
        _scope: Option<String>,
        exp: Option<i64>,
        #[serde(rename = "iat")]
        _iat: Option<i64>,
        #[serde(rename = "aud")]
        _aud: Option<String>,
        #[serde(rename = "sub")]
        _sub: Option<String>,
    }

    let parts: Vec<_> = token.split('.').collect();
    let [_, claims, _] = parts[..] else {
        return Err(Failure::text(
            "jwt: invalid token received, token must have 3 parts",
        ));
    };
    let claims = RAW_URL.decode(claims).map_err(|err| match err {
        DecodeError::InvalidByte(i, _) => {
            Failure::text(format!("illegal base64 data at input byte {i}"))
        }
        err => Failure::Permanent(Error::new(err)),
    })?;

    // Go ignores what follows the first value.
    let mut values = serde_json::Deserializer::from_slice(&claims).into_iter::<Option<Claims>>();
    let claims = match values.next() {
        Some(Ok(claims)) => claims,
        // Go takes the end of the data for a lost connection and repeats the request.
        None => return Err(Failure::Temporary(Error::text("EOF"))),
        Some(Err(err)) if err.is_eof() => {
            return Err(Failure::Temporary(Error::text("unexpected EOF")));
        }
        Some(Err(err)) => return Err(Failure::Permanent(Error::new(err))),
    };

    let expiry = claims.and_then(|claims| claims.exp);
    Ok(expiry
        .and_then(|seconds| u64::try_from(seconds).ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs))
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::encoding::AsDer;
    use aws_lc_rs::rsa::KeySize;
    use base64::prelude::BASE64_STANDARD;
    use imgproxy_storage_testsuite::{Delay, Server, response};

    use super::*;

    #[tokio::test]
    async fn stalled_refresh_ends() {
        let tokens = Server::start(|_| {
            let mut res = response(200, "{}");
            res.extensions_mut()
                .insert(Delay(Duration::from_secs(3600)));
            res
        })
        .await;

        let der = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let der = BASE64_STANDARD.encode(der.as_der().unwrap().as_ref());
        let key = json!({
            "type": SERVICE_ACCOUNT, "client_email": "a@example.com", "token_uri": tokens.url(),
            "private_key": format!("-----BEGIN PRIVATE KEY-----\n{der}\n-----END PRIVATE KEY-----\n"),
        });
        let Auth::ServiceAccount(account) =
            Auth::new(&key.to_string(), "", &Env::default()).unwrap()
        else {
            unreachable!()
        };
        account.cache.lock().await.token = Some(Token {
            value: HeaderValue::from_static("Bearer OLD"),
            is_empty: false,
            expires: Some(Instant::now() + EARLY_REFRESH / 2),
        });

        account.headers().await.unwrap();
        assert!(account.cache.lock().await.is_refreshing);
        while tokens.take_requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        tokio::time::pause();
        tokio::time::advance(EXCHANGE_TIMEOUT + Duration::from_secs(1)).await;
        tokio::time::resume();

        let end = Instant::now() + Duration::from_secs(10);
        while Arc::strong_count(&account) > 1 {
            assert!(Instant::now() < end, "the refresh still runs");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let cache = account.cache.lock().await;
        assert!(!cache.is_refreshing && cache.has_refresh_failed);
    }
}
