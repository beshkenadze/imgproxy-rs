use std::time::Duration;

use aws_types::SdkConfig;
use aws_types::region::Region;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};
use tokio::time::timeout;

use crate::{error, string};

const DEFAULT_REGION: &str = "us-west-1";
const TIMEOUT: Duration = Duration::from_secs(30);

static IMGPROXY_ENV_AWS_SECRET_ID: env::String = env::string("IMGPROXY_ENV_AWS_SECRET_ID");
static IMGPROXY_ENV_AWS_SECRET_VERSION_ID: env::String =
    env::string("IMGPROXY_ENV_AWS_SECRET_VERSION_ID");
static IMGPROXY_ENV_AWS_SECRET_VERSION_STAGE: env::String =
    env::string("IMGPROXY_ENV_AWS_SECRET_VERSION_STAGE");
static IMGPROXY_ENV_AWS_SECRET_REGION: env::String = env::string("IMGPROXY_ENV_AWS_SECRET_REGION");
static IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH: env::String =
    env::string("IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH");
static IMGPROXY_ENV_AWS_SSM_PARAMETERS_REGION: env::String =
    env::string("IMGPROXY_ENV_AWS_SSM_PARAMETERS_REGION");

/// The config of the SDK with the first region that is set.
async fn load_config(env: &Env, region: String) -> Result<SdkConfig> {
    let conf = imgproxy_aws::load_config(env).await?;

    let region = if region.is_empty() {
        conf.region()
            .cloned()
            .unwrap_or(Region::from_static(DEFAULT_REGION))
    } else {
        Region::new(region)
    };
    Ok(conf.into_builder().region(region).build())
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn timed_out(context: &str) -> Error {
    Error::text(format!("{context}: context deadline exceeded"))
}

pub(crate) async fn load_secret(env: &mut Env) -> Result<()> {
    const CONTEXT: &str = "can't retrieve config from AWS Secrets Manager";

    let secret_id = string(env, &IMGPROXY_ENV_AWS_SECRET_ID)?;
    let version_id = non_empty(string(env, &IMGPROXY_ENV_AWS_SECRET_VERSION_ID)?);
    let version_stage = non_empty(string(env, &IMGPROXY_ENV_AWS_SECRET_VERSION_STAGE)?);
    let region = string(env, &IMGPROXY_ENV_AWS_SECRET_REGION)?;

    if secret_id.is_empty() {
        return Ok(());
    }

    let conf = load_config(env, region)
        .await
        .map_err(|err| err.with_prefix("can't load AWS Secrets Manager config"))?;

    let client = aws_sdk_secretsmanager::Client::new(&conf);

    let version_stage = version_stage.filter(|_| version_id.is_none());
    let request = client
        .get_secret_value()
        .secret_id(secret_id)
        .set_version_id(version_id)
        .set_version_stage(version_stage)
        .send();

    let output = timeout(TIMEOUT, request)
        .await
        .map_err(|_| timed_out(CONTEXT))?
        .map_err(|err| error(&err).with_prefix(CONTEXT))?;

    match output.secret_string() {
        Some(secret) => env::unmarshal_env(secret, "AWS Secrets Manager", env),
        None => Ok(()),
    }
}

pub(crate) async fn load_ssm_parameters(env: &mut Env) -> Result<()> {
    const CONTEXT: &str = "can't retrieve parameters from AWS SSM";

    let path = string(env, &IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH)?;
    let region = string(env, &IMGPROXY_ENV_AWS_SSM_PARAMETERS_REGION)?;

    if path.is_empty() {
        return Ok(());
    }

    let conf = load_config(env, region)
        .await
        .map_err(|err| err.with_prefix("can't load AWS SSM config"))?;

    let client = aws_sdk_ssm::Client::new(&conf);

    let load = async {
        let mut next_token = None;
        loop {
            let output = client
                .get_parameters_by_path()
                .path(&path)
                .with_decryption(true)
                .set_next_token(next_token)
                .send()
                .await
                .map_err(|err| error(&err).with_prefix(CONTEXT))?;

            for parameter in output.parameters() {
                if parameter.data_type() != Some("text") {
                    continue;
                }
                if let (Some(name), Some(value)) = (parameter.name(), parameter.value()) {
                    set_parameter(env, &path, name, value)?;
                }
            }

            next_token = output.next_token;
            if next_token.is_none() {
                return Ok(());
            }
        }
    };

    timeout(TIMEOUT, load)
        .await
        .map_err(|_| timed_out(CONTEXT))?
}

fn set_parameter(env: &mut Env, path: &str, name: &str, value: &str) -> Result<()> {
    let name = name.strip_prefix(path).unwrap_or(name);
    let name = name.strip_prefix('/').unwrap_or(name).replace('/', "_");

    // The cases that Go's os.Setenv rejects.
    if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
        return Err(Error::text(format!(
            "can't set {name} env variable from AWS SSM: setenv: invalid argument"
        )));
    }
    env.insert(name, value);
    Ok(())
}
