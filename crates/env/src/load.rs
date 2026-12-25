use imgproxy_base::errctx::{Error, Result};

use crate::{Env, dotenv, parsers, types};

pub static IMGPROXY_ENV_LOCAL_FILE_PATH: types::ExistingFilePath =
    types::existing_file_path("IMGPROXY_ENV_LOCAL_FILE_PATH");

/// Completes `env` with the variables of the local file; they override the ones
/// that are already set.
///
/// Go reads the sources in the cloud here first. They are in
/// `imgproxy-env-cloud`, which the application calls before this function.
pub fn load(env: &mut Env) -> Result<()> {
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
