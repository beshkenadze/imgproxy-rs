//! Go `azidentity.DefaultAzureCredential`.

use std::error::Error as StdError;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use azure_core::credentials::{AccessToken, Secret, TokenCredential};
use azure_core::error::ErrorKind;
use azure_core::time::OffsetDateTime;
use azure_identity::{
    AzureCliCredential, AzureDeveloperCliCredential, ClientSecretCredential,
    ManagedIdentityCredential, ManagedIdentityCredentialOptions, UserAssignedId,
    WorkloadIdentityCredential, WorkloadIdentityCredentialOptions,
};
use http::HeaderValue;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use tokio::sync::Mutex;

const SCOPE: &str = "https://storage.azure.com/.default";
const SELECTION: &str = "AZURE_TOKEN_CREDENTIALS";
/// A token is replaced so long before its end.
const EARLY_REFRESH: Duration = Duration::from_secs(5 * 60);

const METADATA_URL: &str = "http://169.254.169.254/metadata/identity/oauth2/token";
const METADATA_PROBE_TIMEOUT: Duration = Duration::from_secs(1);

type Source = (&'static str, azure_core::Result<Arc<dyn TokenCredential>>);

const ENVIRONMENT: &str = "EnvironmentCredential";
const WORKLOAD_IDENTITY: &str = "WorkloadIdentityCredential";
const MANAGED_IDENTITY: &str = "ManagedIdentityCredential";
const AZURE_CLI: &str = "AzureCLICredential";
const AZURE_DEVELOPER_CLI: &str = "AzureDeveloperCLICredential";
const AZURE_POWERSHELL: &str = "AzurePowerShellCredential";

const PRODUCTION: [&str; 3] = [ENVIRONMENT, WORKLOAD_IDENTITY, MANAGED_IDENTITY];
/// Go tries also `AzurePowerShellCredential`, which the Rust SDK does not have.
const DEVELOPMENT: [&str; 2] = [AZURE_CLI, AZURE_DEVELOPER_CLI];

/// Takes the tokens from the first source that is available.
pub(crate) struct DefaultCredential {
    sources: Vec<Source>,
    metadata: Metadata,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The source that gave the last token: the others are not asked again.
    source: Option<Arc<dyn TokenCredential>>,
    token: Option<AccessToken>,
}

/// What the managed identity knows about the metadata service of a machine.
struct Metadata {
    url: String,
    /// The tokens come from this service and not from a hosting platform.
    is_used: bool,
    /// An identity is selected with `AZURE_CLIENT_ID`.
    is_user_assigned: bool,
    has_answered: AtomicBool,
}

impl DefaultCredential {
    pub(crate) fn new(env: &Env) -> Result<Self> {
        let sources = select(env)?
            .into_iter()
            .map(|name| Ok((name, create(name, env)?)))
            .collect::<Result<_>>()?;

        Ok(Self {
            sources,
            metadata: Metadata {
                url: METADATA_URL.to_owned(),
                is_used: get(env, "IDENTITY_ENDPOINT").is_none()
                    && get(env, "MSI_ENDPOINT").is_none(),
                is_user_assigned: get(env, "AZURE_CLIENT_ID").is_some(),
                has_answered: AtomicBool::new(false),
            },
            state: Mutex::default(),
        })
    }

    pub(crate) async fn authorization(&self) -> Result<HeaderValue> {
        let mut state = self.state.lock().await;

        let is_fresh =
            |token: &AccessToken| token.expires_on > OffsetDateTime::now_utc() + EARLY_REFRESH;
        if !state.token.as_ref().is_some_and(is_fresh) {
            let token = match &state.source {
                Some(source) => source.get_token(&[SCOPE], None).await?,
                None => {
                    let (source, token) = self.find_source().await?;
                    state.source = Some(source);
                    token
                }
            };
            state.token = Some(token);
        }

        let token = state.token.as_ref().map_or("", |t| t.token.secret());
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// Goes to the next source only if this one is not available. After a failed
    /// authentication another identity must not be used.
    async fn find_source(&self) -> Result<(Arc<dyn TokenCredential>, AccessToken)> {
        let mut errors = String::new();

        for (name, source) in &self.sources {
            let (err, is_unavailable) = match self.try_source(name, source).await {
                Ok(found) => return Ok(found),
                Err(err) => err,
            };

            errors += &format!("\n\t{name}: {err}");
            if !is_unavailable {
                break;
            }
        }

        Err(Error::text(format!(
            "DefaultAzureCredential: failed to acquire a token.\nAttempted credentials:{errors}"
        )))
    }

    /// An error comes with whether the source is only unavailable.
    async fn try_source(
        &self,
        name: &str,
        source: &azure_core::Result<Arc<dyn TokenCredential>>,
    ) -> std::result::Result<(Arc<dyn TokenCredential>, AccessToken), (String, bool)> {
        let source = match source {
            Ok(source) => source,
            Err(err) => {
                // Go has these platforms: the next source would be another identity.
                let is_not_ported = err
                    .to_string()
                    .ends_with(" managed identity isn't supported");
                return Err((err.to_string(), !is_not_ported));
            }
        };

        if name == MANAGED_IDENTITY && self.sources.len() > 1 {
            self.metadata.probe().await.map_err(|err| (err, true))?;
        }

        match source.get_token(&[SCOPE], None).await {
            Ok(token) => Ok((source.clone(), token)),
            Err(err) => {
                let is_unavailable = match name {
                    AZURE_CLI | AZURE_DEVELOPER_CLI => true,
                    MANAGED_IDENTITY => self.metadata.is_unavailable(&err),
                    _ => false,
                };
                Err((err.to_string(), is_unavailable))
            }
        }
    }
}

impl Metadata {
    /// Fails if no machine answers.
    async fn probe(&self) -> std::result::Result<(), String> {
        if !self.is_used || self.has_answered.load(Ordering::Relaxed) {
            return Ok(());
        }

        let request = reqwest::Client::new().get(&self.url);
        match request.timeout(METADATA_PROBE_TIMEOUT).send().await {
            Ok(_) => {
                self.has_answered.store(true, Ordering::Relaxed);
                Ok(())
            }
            Err(err) if err.is_timeout() => Err("managed identity timed out. See \
                 https://aka.ms/azsdk/go/identity/troubleshoot#dac for more information"
                .to_owned()),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Whether the error means that the machine has no identity.
    fn is_unavailable(&self, err: &azure_core::Error) -> bool {
        if !self.is_used {
            return false;
        }

        std::iter::successors(Some(err as &(dyn StdError + 'static)), |&err| err.source())
            .filter_map(|err| err.downcast_ref::<azure_core::Error>())
            .any(|err| match err.kind() {
                ErrorKind::HttpResponse { status, .. } => match u16::from(*status) {
                    400 => !self.is_user_assigned,
                    // The proxy of Docker Desktop.
                    403 => err.to_string().contains("unreachable"),
                    _ => false,
                },
                // Something else listens on this address.
                ErrorKind::DataConversion => true,
                _ => false,
            })
    }
}

fn get<'e>(env: &'e Env, name: &str) -> Option<&'e str> {
    env.get(name).filter(|value| !value.is_empty())
}

fn not_ported(what: &str) -> Error {
    Error::text(format!("{what}: this credential is not ported"))
}

fn select(env: &Env) -> Result<Vec<&'static str>> {
    let Some(value) = env.get(SELECTION) else {
        return Ok([&PRODUCTION[..], &DEVELOPMENT].concat());
    };

    match value {
        "dev" => return Ok(DEVELOPMENT.to_vec()),
        "prod" => return Ok(PRODUCTION.to_vec()),
        _ => {}
    }

    if value.eq_ignore_ascii_case(AZURE_POWERSHELL) {
        return Err(not_ported(&format!("{SELECTION}={value}")));
    }
    PRODUCTION
        .into_iter()
        .chain(DEVELOPMENT)
        .find(|name| value.eq_ignore_ascii_case(name))
        .map(|name| vec![name])
        .ok_or_else(|| {
            Error::text(format!(
                "invalid {SELECTION} value {value:?}. Valid values are \"dev\", \"prod\", or the \
                 name of any credential type in the default chain. See \
                 https://aka.ms/azsdk/go/identity/docs#DefaultAzureCredential for more information"
            ))
        })
}

/// The inner error is reported when no source has a token, as in Go.
fn create(name: &str, env: &Env) -> Result<azure_core::Result<Arc<dyn TokenCredential>>> {
    let owned = |name| get(env, name).map(str::to_owned);

    Ok(match name {
        ENVIRONMENT => return environment(env),
        WORKLOAD_IDENTITY => match (
            get(env, "AZURE_CLIENT_ID"),
            get(env, "AZURE_TENANT_ID"),
            get(env, "AZURE_FEDERATED_TOKEN_FILE"),
        ) {
            (Some(client_id), Some(tenant_id), Some(token_file)) => {
                WorkloadIdentityCredential::new(Some(WorkloadIdentityCredentialOptions {
                    client_id: Some(client_id.to_owned()),
                    tenant_id: Some(tenant_id.to_owned()),
                    token_file_path: Some(token_file.into()),
                    ..Default::default()
                }))
                .map(|credential| credential as _)
            }
            // The SDK would look for them in the process.
            _ => Err(missing(
                "no client ID, tenant ID or token file specified. Check pod configuration",
            )),
        },
        MANAGED_IDENTITY => {
            ManagedIdentityCredential::new(Some(ManagedIdentityCredentialOptions {
                user_assigned_id: owned("AZURE_CLIENT_ID").map(UserAssignedId::ClientId),
                ..Default::default()
            }))
            .map(|credential| credential as _)
        }
        AZURE_CLI => AzureCliCredential::new(None).map(|credential| credential as _),
        _ => AzureDeveloperCliCredential::new(None).map(|credential| credential as _),
    })
}

fn missing(message: &'static str) -> azure_core::Error {
    azure_core::Error::with_message(azure_core::error::ErrorKind::Credential, message)
}

/// Go `azidentity.NewEnvironmentCredential`.
fn environment(env: &Env) -> Result<azure_core::Result<Arc<dyn TokenCredential>>> {
    let Some(tenant_id) = get(env, "AZURE_TENANT_ID") else {
        return Ok(Err(missing("missing environment variable AZURE_TENANT_ID")));
    };
    let Some(client_id) = get(env, "AZURE_CLIENT_ID") else {
        return Ok(Err(missing("missing environment variable AZURE_CLIENT_ID")));
    };

    if let Some(secret) = get(env, "AZURE_CLIENT_SECRET") {
        let secret = Secret::new(secret.to_owned());
        return Ok(
            ClientSecretCredential::new(tenant_id, client_id.to_owned(), secret, None)
                .map(|credential| credential as _),
        );
    }

    for name in ["AZURE_CLIENT_CERTIFICATE_PATH", "AZURE_USERNAME"] {
        if get(env, name).is_some() {
            return Err(not_ported(name));
        }
    }

    Ok(Err(missing(
        "incomplete environment variable configuration. Only AZURE_TENANT_ID and \
         AZURE_CLIENT_ID are set",
    )))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use azure_core::credentials::TokenRequestOptions;
    use azure_core::http::StatusCode;
    use imgproxy_storage_testsuite::{Server, response};

    use super::*;

    /// A source that gives a token or fails.
    #[derive(Debug)]
    struct Fake {
        failure: Option<fn() -> azure_core::Error>,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl TokenCredential for Fake {
        async fn get_token(
            &self,
            _: &[&str],
            _: Option<TokenRequestOptions<'_>>,
        ) -> azure_core::Result<AccessToken> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            match self.failure {
                // The SDK wraps its errors like this.
                Some(failure) => Err(azure_core::Error::with_error(
                    ErrorKind::Credential,
                    failure(),
                    "authentication failed",
                )),
                None => Ok(AccessToken::new(
                    Secret::new("TOKEN"),
                    OffsetDateTime::now_utc() + Duration::from_secs(3600),
                )),
            }
        }
    }

    fn fake(failure: Option<fn() -> azure_core::Error>) -> Arc<Fake> {
        Arc::new(Fake {
            failure,
            calls: AtomicUsize::new(0),
        })
    }

    /// Whether the credential asks the source after the failed one.
    async fn goes_on(name: &'static str, failure: fn() -> azure_core::Error, env: &Env) -> bool {
        let server = Server::start(|_| response(400, "")).await;
        let next = fake(None);
        let mut credential = DefaultCredential::new(env).unwrap();
        credential.sources = vec![
            (name, Ok(fake(Some(failure)) as _)),
            ("Next", Ok(next.clone() as _)),
        ];
        credential.metadata.url = server.url().to_owned();

        let res = credential.authorization().await;
        let is_asked = next.calls.load(Ordering::Relaxed) > 0;
        assert_eq!(res.is_ok(), is_asked);
        if let Err(err) = res {
            let err = err.to_string();
            assert!(err.contains(name) && !err.contains("Next"), "{err}");
        }
        is_asked
    }

    fn http_error(status: StatusCode, message: &'static str) -> azure_core::Error {
        let kind = ErrorKind::HttpResponse {
            status,
            error_code: None,
            raw_response: None,
        };
        azure_core::Error::with_message(kind, message)
    }

    #[tokio::test]
    async fn failed_authentication_ends_the_chain() {
        let env = Env::default();
        let unauthorized = || http_error(StatusCode::Unauthorized, "invalid client secret");

        assert!(!goes_on(ENVIRONMENT, unauthorized, &env).await);
        assert!(!goes_on(WORKLOAD_IDENTITY, unauthorized, &env).await);
        assert!(!goes_on(MANAGED_IDENTITY, unauthorized, &env).await);
        assert!(goes_on(AZURE_CLI, unauthorized, &env).await);
        assert!(goes_on(AZURE_DEVELOPER_CLI, unauthorized, &env).await);
    }

    #[tokio::test]
    async fn machine_without_an_identity_is_unavailable() {
        let no_identity = || http_error(StatusCode::BadRequest, "no identity");
        let docker = || http_error(StatusCode::Forbidden, "The request failed: unreachable");
        let forbidden = || http_error(StatusCode::Forbidden, "The request failed: no");
        let not_json = || azure_core::Error::with_message(ErrorKind::DataConversion, "x");

        let env = Env::default();
        assert!(goes_on(MANAGED_IDENTITY, no_identity, &env).await);
        assert!(goes_on(MANAGED_IDENTITY, docker, &env).await);
        assert!(!goes_on(MANAGED_IDENTITY, forbidden, &env).await);
        assert!(goes_on(MANAGED_IDENTITY, not_json, &env).await);

        let selected = Env::from_pairs([("AZURE_CLIENT_ID", "id")]);
        assert!(!goes_on(MANAGED_IDENTITY, no_identity, &selected).await);
        let platform = Env::from_pairs([("IDENTITY_ENDPOINT", "http://127.0.0.1:1")]);
        assert!(!goes_on(MANAGED_IDENTITY, no_identity, &platform).await);
    }

    #[tokio::test]
    async fn source_that_cannot_start_is_skipped_unless_go_has_it() {
        for (message, is_skipped) in [
            ("missing environment variable AZURE_TENANT_ID", true),
            ("Cloud Shell managed identity isn't supported", false),
        ] {
            let next = fake(None);
            let mut credential = DefaultCredential::new(&Env::default()).unwrap();
            credential.sources = vec![
                (MANAGED_IDENTITY, Err(missing(message))),
                ("Next", Ok(next as _)),
            ];
            assert_eq!(credential.authorization().await.is_ok(), is_skipped);
        }
    }

    #[tokio::test]
    async fn managed_identity_is_not_asked_without_a_metadata_service() {
        let managed = fake(None);
        let mut credential = DefaultCredential::new(&Env::default()).unwrap();
        credential.sources = vec![
            (MANAGED_IDENTITY, Ok(managed.clone() as _)),
            (AZURE_CLI, Ok(fake(None) as _)),
        ];
        credential.metadata.url = "http://127.0.0.1:1".to_owned();

        credential.authorization().await.unwrap();
        assert_eq!(managed.calls.load(Ordering::Relaxed), 0);
    }

    fn names(pairs: &[(&str, &str)]) -> Result<Vec<&'static str>> {
        let credential = DefaultCredential::new(&Env::from_pairs(pairs.iter().copied()))?;
        Ok(credential.sources.iter().map(|(name, _)| *name).collect())
    }

    #[test]
    fn selection() {
        let all = [&PRODUCTION[..], &DEVELOPMENT].concat();
        assert_eq!(names(&[]).unwrap(), all);
        assert_eq!(names(&[(SELECTION, "prod")]).unwrap(), PRODUCTION);
        assert_eq!(names(&[(SELECTION, "dev")]).unwrap(), DEVELOPMENT);
        assert_eq!(
            names(&[(SELECTION, "azureclicredential")]).unwrap(),
            [AZURE_CLI]
        );

        let data: serde_json::Value =
            serde_json::from_str(include_str!("../testdata/go.json")).unwrap();
        let err = names(&[(SELECTION, "x")]).unwrap_err();
        assert_eq!(err.to_string(), data["errors"]["selection"]);
    }

    #[test]
    fn credentials_that_are_not_ported() {
        let ids = [("AZURE_TENANT_ID", "t"), ("AZURE_CLIENT_ID", "c")];

        for (name, value) in [
            ("AZURE_CLIENT_CERTIFICATE_PATH", "x"),
            ("AZURE_USERNAME", "x"),
            (SELECTION, AZURE_POWERSHELL),
        ] {
            let err = names(&[ids[0], ids[1], (name, value)]).unwrap_err();
            assert!(err.to_string().contains(name), "{err}");
        }

        // The secret wins over the certificate, and nothing works without IDs.
        let path = ("AZURE_CLIENT_CERTIFICATE_PATH", "x");
        names(&[ids[0], ids[1], path, ("AZURE_CLIENT_SECRET", "s")]).unwrap();
        names(&[path]).unwrap();
    }
}
