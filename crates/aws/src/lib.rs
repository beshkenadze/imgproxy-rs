//! The AWS glue that `storage/s3`, `monitoring/cloudwatch` and `env/aws.go`
//! share in the port. Not a Go package: the Go SDK needs no such glue.
//!
//! ```no_run
//! # async fn example(env: &imgproxy_env::Env, client: reqwest::Client) -> imgproxy_base::errctx::Result<()> {
//! // Go `config.LoadDefaultConfig`. Its requests go through a plain default
//! // client (Go `http.BuildableClient`).
//! let conf = imgproxy_aws::load_config(env).await?;
//!
//! // Go `conf.HTTPClient = &http.Client{Transport: trans}`: the services created
//! // from `conf` use this client, the credential providers keep the default one.
//! let conf = imgproxy_aws::with_client(&conf, client);
//!
//! // The endpoint of the service (AWS_ENDPOINT_URL[_<SERVICE>]) comes with the
//! // config, from the snapshot or the profile.
//! let sts = aws_sdk_sts::Client::new(&conf);
//! # Ok(()) }
//! ```
//!
//! Add the `aws-sdk-*` crates with `--no-default-features --features rt-tokio`:
//! their default features bring a second HTTP and TLS stack.
//!
//! `load_config` takes these variables from the [`Env`] snapshot: the static
//! keys, the web identity, region, profile, both shared files, `AWS_CA_BUNDLE`,
//! `AWS_MAX_ATTEMPTS`, `AWS_RETRY_MODE`, FIPS and dual-stack endpoints, checksum
//! modes, request compression, `AWS_SDK_UA_APP_ID`, the endpoints, the settings
//! of single services, and the proxies. The SDK
//! offers no way to pass the others in, it reads them from the process:
//! `AWS_CONTAINER_*`, `AWS_EC2_METADATA_*`, `AWS_ACCOUNT_ID_ENDPOINT_MODE`,
//! `AWS_AUTH_SCHEME_PREFERENCE`, `AWS_SIGV4A_SIGNING_REGION_SET`,
//! `AWS_LOGIN_CACHE_DIRECTORY`, `HOME`, and the STS and SSO endpoints of the
//! credential providers.

mod config;
mod http_client;

use aws_types::SdkConfig;

pub use config::{load_config, parse_bool, service_endpoint};
pub use http_client::HttpClient;

/// Makes the services created from the config send their requests through
/// `client`.
pub fn with_client(conf: &SdkConfig, client: reqwest::Client) -> SdkConfig {
    conf.to_builder()
        .http_client(HttpClient::new(client))
        .build()
}
