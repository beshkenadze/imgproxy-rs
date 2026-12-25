use std::borrow::Cow;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use aws_config::ecs::EcsCredentialsProvider;
use aws_config::imds::credentials::ImdsCredentialsProvider;
use aws_config::meta::credentials::CredentialsProviderChain;
use aws_config::profile::{self, ProfileFileCredentialsProvider, ProfileSet};
use aws_config::provider_config::ProviderConfig;
use aws_config::retry::{RetryConfig, RetryMode};
use aws_config::stalled_stream_protection::StalledStreamProtectionConfig;
use aws_config::web_identity_token::{StaticConfiguration, WebIdentityTokenCredentialsProvider};
use aws_config::{AppName, BehaviorVersion, ConfigLoader, Region};
use aws_credential_types::{Credentials, Token};
use aws_runtime::env_config::EnvConfigValue;
use aws_runtime::env_config::file::{EnvConfigFileKind, EnvConfigFiles};
use aws_types::SdkConfig;
use aws_types::os_shim_internal as shim;
use aws_types::service_config::{LoadServiceConfig, ServiceConfigKey};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_base::oserr::errno_text;
use imgproxy_env::Env;

use crate::HttpClient;

const MAX_REDIRECTS: usize = 10;
const IGNORE_ENDPOINTS: &str = "AWS_IGNORE_CONFIGURED_ENDPOINT_URLS";

/// Go `config.LoadDefaultConfig`. As in Go, it does not look for the region in
/// the EC2 metadata, so the region of the result can be empty.
///
/// Credentials are resolved in the order of Go and only when they are needed.
pub async fn load_config(env: &Env) -> Result<SdkConfig> {
    let profile_name = first(env, &["AWS_PROFILE", "AWS_DEFAULT_PROFILE"]);
    let profile_files = profile_files(env);
    let profile = load_profile(&profile_files, profile_name).await?;
    let from_profile = |key| profile.get(key).filter(|v| !v.is_empty());

    let ca_bundle = get(env, "AWS_CA_BUNDLE").or_else(|| from_profile("ca_bundle"));
    let http_client = HttpClient::new(default_client(env, ca_bundle)?);

    let region = first(env, &["AWS_REGION", "AWS_DEFAULT_REGION"])
        .or_else(|| from_profile("region"))
        .map(|region| Region::new(region.to_owned()));

    let mut loader = aws_config::defaults(BehaviorVersion::latest())
        .http_client(http_client.clone())
        .profile_files(profile_files.clone())
        .region(FixedRegion(region.clone()))
        // Its own provider looks for the region in the EC2 metadata. No service
        // that is used here takes such a token.
        .token_provider(Token::new("", None))
        // Go does not have it.
        .stalled_stream_protection(StalledStreamProtectionConfig::disabled());
    if let Some(name) = profile_name {
        loader = loader.profile_name(name);
    }

    if let Some(credentials) = static_credentials(env) {
        loader = loader.credentials_provider(credentials);
    } else if let Some(token_file) = get(env, "AWS_WEB_IDENTITY_TOKEN_FILE") {
        let role_arn =
            get(env, "AWS_ROLE_ARN").ok_or_else(|| Error::text("role ARN is not set"))?;
        let conf = ProviderConfig::without_region()
            .with_region(region)
            .with_http_client(http_client);

        loader = loader.credentials_provider(
            WebIdentityTokenCredentialsProvider::builder()
                .static_configuration(StaticConfiguration {
                    web_identity_token_file: token_file.into(),
                    role_arn: role_arn.to_owned(),
                    session_name: get(env, "AWS_ROLE_SESSION_NAME")
                        .unwrap_or("imgproxy")
                        .to_owned(),
                })
                .configure(&conf)
                .build(),
        );
    } else if region.is_none() {
        loader = loader.credentials_provider(credentials_without_region(
            http_client,
            profile_files,
            profile_name,
        ));
    }

    let ignores_endpoints = parse_bool(env, IGNORE_ENDPOINTS)?.unwrap_or_else(|| {
        from_profile("ignore_configured_endpoint_urls")
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    });
    let endpoint = get(env, "AWS_ENDPOINT_URL")
        .or_else(|| from_profile("endpoint_url"))
        .filter(|_| !ignores_endpoints)
        .map(str::to_owned);

    let loader = apply_retries(loader, env, from_profile)?;
    let mut conf = apply_settings(loader, env)?.load().await.into_builder();

    // The SDK takes both from the process.
    conf.set_endpoint_url(endpoint);
    conf.set_token_provider(None);
    let conf = conf.service_config(ServiceConfig {
        env: env.clone(),
        profile,
        ignores_endpoints,
    });

    Ok(conf.build())
}

/// Where the clients of the services look for their own settings.
struct ServiceConfig {
    env: Env,
    profile: ProfileSet,
    ignores_endpoints: bool,
}

/// The variables can be secrets.
impl fmt::Debug for ServiceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceConfig").finish_non_exhaustive()
    }
}

impl LoadServiceConfig for ServiceConfig {
    fn load_config(&self, key: ServiceConfigKey<'_>) -> Option<String> {
        let from_env = if key.env() == "AWS_ENDPOINT_URL" {
            if self.ignores_endpoints {
                return None;
            }
            let service = key.service_id().to_uppercase().replace(' ', "_");
            configured_endpoint(&self.env, &service)
        } else {
            get(&self.env, key.env())
        };

        from_env.map(str::to_owned).or_else(|| {
            EnvConfigValue::new()
                .profile(key.profile())
                .service_id(key.service_id())
                .load(&shim::Env::from_slice(&[]), Some(&self.profile))
                .map(|(value, _)| value.into_owned())
        })
    }
}

/// The endpoint that `AWS_ENDPOINT_URL_<SERVICE>` or `AWS_ENDPOINT_URL` sets.
/// `service` is the SDK ID in upper case with `_` for spaces, like
/// `SECRETS_MANAGER`.
pub fn service_endpoint(env: &Env, service: &str) -> Option<String> {
    // [`load_config`] fails if the value is invalid.
    if let Ok(Some(true)) = parse_bool(env, IGNORE_ENDPOINTS) {
        return None;
    }

    configured_endpoint(env, service).map(str::to_owned)
}

fn configured_endpoint<'e>(env: &'e Env, service: &str) -> Option<&'e str> {
    get(env, &format!("AWS_ENDPOINT_URL_{service}")).or_else(|| get(env, "AWS_ENDPOINT_URL"))
}

fn get<'e>(env: &'e Env, name: &str) -> Option<&'e str> {
    env.get(name).filter(|value| !value.is_empty())
}

fn first<'e>(env: &'e Env, names: &[&str]) -> Option<&'e str> {
    names.iter().find_map(|name| get(env, name))
}

/// Parses the value of a variable, or fails as Go does.
fn parse<T>(
    env: &Env,
    name: &str,
    hint: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>> {
    let Some(value) = get(env, name) else {
        return Ok(None);
    };

    parse(value).map(Some).ok_or_else(|| {
        Error::text(format!(
            "invalid value for environment variable, {name}={value}, {hint}"
        ))
    })
}

/// A boolean variable that a service client takes, like
/// `AWS_S3_USE_ARN_REGION`. Fails if the value is not `true` or `false`.
pub fn parse_bool(env: &Env, name: &str) -> Result<Option<bool>> {
    parse(env, name, "need true or false", |value| {
        value.to_ascii_lowercase().parse().ok()
    })
}

fn static_credentials(env: &Env) -> Option<Credentials> {
    let mut credentials = Credentials::builder()
        .provider_name("Environment")
        .access_key_id(first(env, &["AWS_ACCESS_KEY_ID", "AWS_ACCESS_KEY"])?)
        .secret_access_key(first(env, &["AWS_SECRET_ACCESS_KEY", "AWS_SECRET_KEY"])?);
    credentials.set_session_token(get(env, "AWS_SESSION_TOKEN").map(str::to_owned));
    credentials.set_account_id(get(env, "AWS_ACCOUNT_ID").map(Into::into));

    Some(credentials.build())
}

/// The rest of the default chain of the SDK. If there is no region, that chain
/// looks for it in the EC2 metadata, and Go does not.
fn credentials_without_region(
    http_client: HttpClient,
    profile_files: EnvConfigFiles,
    profile_name: Option<&str>,
) -> CredentialsProviderChain {
    let conf = ProviderConfig::without_region().with_http_client(http_client);

    let mut profile = ProfileFileCredentialsProvider::builder()
        .configure(&conf)
        .profile_files(profile_files);
    if let Some(name) = profile_name {
        profile = profile.profile_name(name);
    }
    let ecs = EcsCredentialsProvider::builder().configure(&conf);
    let ec2 = ImdsCredentialsProvider::builder().configure(&conf);

    CredentialsProviderChain::first_try("Profile", profile.build())
        .or_else("EcsContainer", ecs.build())
        .or_else("Ec2InstanceMetadata", ec2.build())
}

fn profile_files(env: &Env) -> EnvConfigFiles {
    let mut files = EnvConfigFiles::builder();

    for (name, kind) in [
        ("AWS_CONFIG_FILE", EnvConfigFileKind::Config),
        (
            "AWS_SHARED_CREDENTIALS_FILE",
            EnvConfigFileKind::Credentials,
        ),
    ] {
        files = match (get(env, name), kind) {
            // Go skips a missing file, the Rust SDK fails.
            (Some(path), kind) if Path::new(path).exists() => files.with_file(kind, path),
            (Some(_), kind) => files.with_contents(kind, ""),
            (None, EnvConfigFileKind::Config) => files.include_default_config_file(true),
            (None, _) => files.include_default_credentials_file(true),
        };
    }

    files.build()
}

async fn load_profile(files: &EnvConfigFiles, name: Option<&str>) -> Result<ProfileSet> {
    let profiles = profile::load(
        &shim::Fs::real(),
        &shim::Env::real(),
        files,
        Some(Cow::Owned(name.unwrap_or("default").to_owned())),
    )
    .await?;

    match name {
        Some(name) if profiles.get_profile(name).is_none() => Err(Error::text(format!(
            "failed to get shared config profile, {name}"
        ))),
        _ => Ok(profiles),
    }
}

fn apply_retries<'p>(
    loader: ConfigLoader,
    env: &Env,
    from_profile: impl Fn(&'static str) -> Option<&'p str>,
) -> Result<ConfigLoader> {
    let attempts = parse(env, "AWS_MAX_ATTEMPTS", "need an integer", |v| {
        v.parse::<u32>().ok()
    })?;
    let mode = parse(env, "AWS_RETRY_MODE", "unknown RetryMode", |v| {
        RetryMode::from_str(v).ok()
    })?;

    if attempts.is_none() && mode.is_none() {
        // The SDK reads the profile.
        return Ok(loader);
    }

    let mode = mode.or_else(|| RetryMode::from_str(from_profile("retry_mode")?).ok());
    let attempts = attempts
        .or_else(|| from_profile("max_attempts")?.parse().ok())
        .filter(|attempts| *attempts > 0);

    let mut retries = match mode {
        Some(RetryMode::Adaptive) => RetryConfig::adaptive(),
        _ => RetryConfig::standard(),
    };
    if let Some(attempts) = attempts {
        retries = retries.with_max_attempts(attempts);
    }

    Ok(loader.retry_config(retries))
}

fn apply_settings(mut loader: ConfigLoader, env: &Env) -> Result<ConfigLoader> {
    const CHECKSUM_HINT: &str = "must be when_supported/when_required";

    if let Some(v) = parse_bool(env, "AWS_USE_FIPS_ENDPOINT")? {
        loader = loader.use_fips(v);
    }
    if let Some(v) = parse_bool(env, "AWS_USE_DUALSTACK_ENDPOINT")? {
        loader = loader.use_dual_stack(v);
    }
    if let Some(v) = parse_bool(env, "AWS_DISABLE_REQUEST_COMPRESSION")? {
        loader = loader.disable_request_compression(v);
    }
    if let Some(v) = parse(
        env,
        "AWS_REQUEST_MIN_COMPRESSION_SIZE_BYTES",
        "must be within 0 and 10485760 inclusively",
        |v| v.parse().ok().filter(|v| *v <= 10_485_760_u32),
    )? {
        loader = loader.request_min_compression_size_bytes(v);
    }
    if let Some(v) = parse(
        env,
        "AWS_REQUEST_CHECKSUM_CALCULATION",
        CHECKSUM_HINT,
        |v| v.parse().ok(),
    )? {
        loader = loader.request_checksum_calculation(v);
    }
    if let Some(v) = parse(
        env,
        "AWS_RESPONSE_CHECKSUM_VALIDATION",
        CHECKSUM_HINT,
        |v| v.parse().ok(),
    )? {
        loader = loader.response_checksum_validation(v);
    }
    if let Some(v) = get(env, "AWS_SDK_UA_APP_ID") {
        loader = loader.app_name(AppName::new(v.to_owned())?);
    }

    Ok(loader)
}

/// Go `awshttp.BuildableClient` with its defaults.
fn default_client(env: &Env, ca_bundle: Option<&str>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30 + 10))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(10)
        .referer(false)
        // Only these redirects keep the method of the request.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            match attempt.status().as_u16() {
                307 | 308 if attempt.previous().len() <= MAX_REDIRECTS => attempt.follow(),
                _ => attempt.stop(),
            }
        }))
        // Keeps the client from reading the process environment.
        .no_proxy();

    // Go never uses a proxy for the loopback addresses.
    let no_proxy = format!(
        "localhost,127.0.0.0/8,::1,{}",
        first(env, &["NO_PROXY", "no_proxy"]).unwrap_or_default()
    );
    let http = first(env, &["HTTP_PROXY", "http_proxy"]).map(reqwest::Proxy::http);
    let https = first(env, &["HTTPS_PROXY", "https_proxy"]).map(reqwest::Proxy::https);
    for proxy in [http, https].into_iter().flatten() {
        builder = builder.proxy(proxy?.no_proxy(reqwest::NoProxy::from_string(&no_proxy)));
    }

    if let Some(path) = ca_bundle {
        let pem = std::fs::read(path)
            .map_err(|err| Error::text(format!("open {path}: {}", errno_text(&err))))?;
        let certs = reqwest::Certificate::from_pem_bundle(&pem)?;
        if certs.is_empty() {
            return Err(Error::text("failed to load custom CA bundle PEM file"));
        }
        builder = builder.tls_certs_only(certs);
    }

    Ok(builder.build()?)
}

/// A region that can be absent. The loader does not look any further.
#[derive(Debug)]
struct FixedRegion(Option<Region>);

impl aws_config::meta::region::ProvideRegion for FixedRegion {
    fn region(&self) -> aws_config::meta::region::future::ProvideRegion<'_> {
        aws_config::meta::region::future::ProvideRegion::ready(self.0.clone())
    }
}
