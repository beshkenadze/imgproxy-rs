//! Port of `env/aws.go` and `env/gcp.go`: the configuration sources in the
//! cloud. They are apart from `imgproxy-env` because of their dependencies.

mod aws;
mod gcp;
#[cfg(test)]
mod tests;

use std::error::Error as StdError;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;

/// The variables that turn the sources on.
const SOURCES: [&str; 3] = [
    "IMGPROXY_ENV_AWS_SECRET_ID",
    "IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH",
    "IMGPROXY_ENV_GCP_SECRET_ID",
];

/// The cloud part of Go `env.Load`.
#[derive(Clone, Debug)]
pub struct Loader {
    /// The Secret Manager of Google Cloud. No variable sets it; tests replace it.
    ///
    /// The endpoints of AWS come from its own variables, such as
    /// `AWS_ENDPOINT_URL_SECRETS_MANAGER`.
    pub gcp_endpoint: String,
}

impl Default for Loader {
    fn default() -> Self {
        Self {
            gcp_endpoint: "https://secretmanager.googleapis.com".to_owned(),
        }
    }
}

impl Loader {
    /// Completes `env` with the variables of the configured sources; they
    /// override the ones that are already set, and a later source sees those of
    /// the earlier ones.
    ///
    /// Blocks, so it must not be called from asynchronous code.
    pub fn load(&self, env: &mut Env) -> Result<()> {
        // Only a configured source can configure another one.
        let is_set = |name| env.get(name).is_some_and(|value| !value.is_empty());
        if !SOURCES.into_iter().any(is_set) {
            return Ok(());
        }

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                aws::load_secret(env).await?;
                aws::load_ssm_parameters(env).await?;
                gcp::load_secret(env, &self.gcp_endpoint).await
            })
    }
}

/// [`Loader::load`] with the real endpoints.
pub fn load(env: &mut Env) -> Result<()> {
    Loader::default().load(env)
}

fn string(env: &Env, desc: &imgproxy_env::String) -> Result<String> {
    let mut value = String::new();
    desc.parse(env, &mut value)?;
    Ok(value)
}

/// Joins an error with its sources, which the cloud SDKs leave out of the text.
fn error(err: &dyn StdError) -> Error {
    let mut message = err.to_string();
    let mut next = err.source();
    while let Some(source) = next {
        let text = source.to_string();
        if !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        next = source.source();
    }
    Error::text(message)
}
