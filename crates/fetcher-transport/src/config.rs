use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_storage_fs as fs;

use crate::generichttp;

static IMGPROXY_USE_ABS: env::Bool = env::bool("IMGPROXY_USE_ABS");
static IMGPROXY_USE_GCS: env::Bool = env::bool("IMGPROXY_USE_GCS");
static IMGPROXY_USE_S3: env::Bool = env::bool("IMGPROXY_USE_S3");
static IMGPROXY_USE_SWIFT: env::Bool = env::bool("IMGPROXY_USE_SWIFT");
static IMGPROXY_SOURCE_URL_QUERY_SEPARATOR: env::String =
    env::string("IMGPROXY_SOURCE_URL_QUERY_SEPARATOR");

static FS_DESC: fs::ConfigDesc = fs::ConfigDesc {
    root: env::string("IMGPROXY_LOCAL_FILESYSTEM_ROOT"),
};

#[derive(Clone)]
pub struct Config {
    pub http: generichttp::Config,
    pub local: fs::Config,
    /// Separates the object key from the query in a storage URL. An empty
    /// separator disables queries.
    pub source_url_query_separator: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            http: generichttp::Config::default(),
            local: fs::Config::default(),
            source_url_query_separator: "?".to_owned(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            check_not_enabled(env, &IMGPROXY_USE_ABS),
            check_not_enabled(env, &IMGPROXY_USE_GCS),
            check_not_enabled(env, &IMGPROXY_USE_S3),
            check_not_enabled(env, &IMGPROXY_USE_SWIFT),
            generichttp::Config::load_from_env(env).map(|http| c.http = http),
            fs::Config::load_from_env(FS_DESC, env).map(|local| c.local = local),
        ])?;

        // An empty separator is a valid value, but the descriptor skips it.
        if let Some(sep) = env.get(IMGPROXY_SOURCE_URL_QUERY_SEPARATOR.name) {
            c.source_url_query_separator = sep.to_owned();
        }

        Ok(c)
    }

    /// The configs of the transports are validated when they are created.
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

/// Fails if the variable turns on a storage that this port does not have.
fn check_not_enabled(env: &Env, desc: &env::Bool) -> Result<()> {
    let mut enabled = false;
    desc.parse(env, &mut enabled)?;

    if enabled {
        return Err(desc.errorf("this storage is not supported by imgproxy-rs"));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_separator_can_be_empty() {
        for (env, expected) in [
            (Env::default(), "?"),
            (
                Env::from_pairs([("IMGPROXY_SOURCE_URL_QUERY_SEPARATOR", "")]),
                "",
            ),
            (
                Env::from_pairs([("IMGPROXY_SOURCE_URL_QUERY_SEPARATOR", "@")]),
                "@",
            ),
        ] {
            let c = Config::load_from_env(&env).unwrap();
            assert_eq!(c.source_url_query_separator, expected);
        }
    }

    #[test]
    fn cloud_storages_are_rejected() {
        for name in [
            "IMGPROXY_USE_ABS",
            "IMGPROXY_USE_GCS",
            "IMGPROXY_USE_S3",
            "IMGPROXY_USE_SWIFT",
        ] {
            let err = Config::load_from_env(&Env::from_pairs([(name, "true")]))
                .err()
                .unwrap()
                .to_string();
            assert!(err.contains(name) && err.contains("not supported"), "{err}");

            Config::load_from_env(&Env::from_pairs([(name, "false")])).unwrap();
        }
    }
}
