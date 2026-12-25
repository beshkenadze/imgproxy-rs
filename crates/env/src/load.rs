use imgproxy_base::errctx::{Error, Result};

use crate::{Env, dotenv, parsers, types};

pub static IMGPROXY_ENV_LOCAL_FILE_PATH: types::ExistingFilePath =
    types::existing_file_path("IMGPROXY_ENV_LOCAL_FILE_PATH");

/// The variables that make Go read AWS Secrets Manager, AWS Systems Manager
/// and GCP Secret Manager. These sources are not ported.
const UNPORTED_SOURCES: [&str; 3] = [
    "IMGPROXY_ENV_AWS_SECRET_ID",
    "IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH",
    "IMGPROXY_ENV_GCP_SECRET_ID",
];

/// Completes `env` with the variables of the configured sources; they
/// override the ones that are already set.
///
/// Unlike Go it fails when a cloud source is configured: ignoring it could
/// start the server without the keys that the source holds.
pub fn load(env: &mut Env) -> Result<()> {
    for name in UNPORTED_SOURCES {
        if env.get(name).is_some_and(|value| !value.is_empty()) {
            return Err(Error::text(format!(
                "{name} is set, but cloud config sources are not ported"
            )));
        }
    }

    load_local_file(env)
}

fn load_local_file(env: &mut Env) -> Result<()> {
    let mut path = String::new();

    // Go ignores this error too: a path to a missing file loads nothing.
    let _ = IMGPROXY_ENV_LOCAL_FILE_PATH.parse(env, &mut path);

    if path.is_empty() {
        return Ok(());
    }

    let data = parsers::read_file(&path)
        .map_err(|err| Error::text(format!("can't read local environment file: {err}")))?;

    unmarshal_env(&data, "local file", env)
}

/// Parses `data` as a dotenv document and adds its variables to `env`, like Go
/// `unmarshalEnv`. `source` names the origin in the errors.
pub fn unmarshal_env(data: &str, source: &str, env: &mut Env) -> Result<()> {
    let vars = dotenv::unmarshal(data, env)
        .map_err(|err| Error::text(format!("can't parse config from {source}: {err}")))?;

    for (k, v) in vars {
        // The cases that Go's os.Setenv rejects.
        if k.is_empty() || k.contains(['=', '\0']) || v.contains('\0') {
            return Err(Error::text(format!(
                "can't set {k} env variable from {source}: setenv: invalid argument"
            )));
        }
        env.insert(k, v);
    }
    Ok(())
}
