use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_storage_abs as abs;
use imgproxy_storage_fs as fs;
use imgproxy_storage_gcs as gcs;
use imgproxy_storage_s3 as s3;
use imgproxy_storage_swift as swift;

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

static S3_DESC: s3::ConfigDesc = s3::ConfigDesc {
    region: env::string("IMGPROXY_S3_REGION"),
    endpoint: env::string("IMGPROXY_S3_ENDPOINT"),
    endpoint_use_path_style: env::bool("IMGPROXY_S3_ENDPOINT_USE_PATH_STYLE"),
    assume_role_arn: env::string("IMGPROXY_S3_ASSUME_ROLE_ARN"),
    assume_role_external_id: env::string("IMGPROXY_S3_ASSUME_ROLE_EXTERNAL_ID"),
    decryption_client_enabled: env::bool("IMGPROXY_S3_USE_DECRYPTION_CLIENT"),
    allowed_buckets: env::string_slice("IMGPROXY_S3_ALLOWED_BUCKETS"),
    denied_buckets: env::string_slice("IMGPROXY_S3_DENIED_BUCKETS"),
    access_points: env::string_map("IMGPROXY_S3_ACCESS_POINTS"),
};

static GCS_DESC: gcs::ConfigDesc = gcs::ConfigDesc {
    key: env::string("IMGPROXY_GCS_KEY"),
    endpoint: env::string("IMGPROXY_GCS_ENDPOINT"),
    allowed_buckets: env::string_slice("IMGPROXY_GCS_ALLOWED_BUCKETS"),
    denied_buckets: env::string_slice("IMGPROXY_GCS_DENIED_BUCKETS"),
};

static ABS_DESC: abs::ConfigDesc = abs::ConfigDesc {
    name: env::string("IMGPROXY_ABS_NAME"),
    endpoint: env::string("IMGPROXY_ABS_ENDPOINT"),
    key: env::string("IMGPROXY_ABS_KEY"),
    allowed_buckets: env::string_slice("IMGPROXY_ABS_ALLOWED_BUCKETS"),
    denied_buckets: env::string_slice("IMGPROXY_ABS_DENIED_BUCKETS"),
};

static SWIFT_DESC: swift::ConfigDesc = swift::ConfigDesc {
    username: env::string("IMGPROXY_SWIFT_USERNAME"),
    api_key: env::string("IMGPROXY_SWIFT_API_KEY"),
    auth_url: env::string("IMGPROXY_SWIFT_AUTH_URL"),
    domain: env::string("IMGPROXY_SWIFT_DOMAIN"),
    tenant: env::string("IMGPROXY_SWIFT_TENANT"),
    auth_version: env::int("IMGPROXY_SWIFT_AUTH_VERSION"),
    connect_timeout: env::duration("IMGPROXY_SWIFT_CONNECT_TIMEOUT_SECONDS"),
    timeout: env::duration("IMGPROXY_SWIFT_TIMEOUT_SECONDS"),
    allowed_buckets: env::string_slice("IMGPROXY_SWIFT_ALLOWED_BUCKETS"),
    denied_buckets: env::string_slice("IMGPROXY_SWIFT_DENIED_BUCKETS"),
};

#[derive(Clone)]
pub struct Config {
    pub http: generichttp::Config,
    pub local: fs::Config,

    pub abs_enabled: bool,
    pub abs: abs::Config,
    pub gcs_enabled: bool,
    pub gcs: gcs::Config,
    pub s3_enabled: bool,
    pub s3: s3::Config,
    pub swift_enabled: bool,
    pub swift: swift::Config,

    /// Separates the object key from the query in a storage URL. An empty
    /// separator disables queries.
    pub source_url_query_separator: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            http: generichttp::Config::default(),
            local: fs::Config::default(),
            abs_enabled: false,
            abs: abs::Config::default(),
            gcs_enabled: false,
            gcs: gcs::Config::default(),
            s3_enabled: false,
            s3: s3::Config::default(),
            swift_enabled: false,
            swift: swift::Config::default(),
            source_url_query_separator: "?".to_owned(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_USE_ABS.parse(env, &mut c.abs_enabled),
            IMGPROXY_USE_GCS.parse(env, &mut c.gcs_enabled),
            IMGPROXY_USE_S3.parse(env, &mut c.s3_enabled),
            IMGPROXY_USE_SWIFT.parse(env, &mut c.swift_enabled),
            generichttp::Config::load_from_env(env).map(|http| c.http = http),
            fs::Config::load_from_env(FS_DESC, env).map(|local| c.local = local),
            abs::Config::load_from_env(ABS_DESC, env).map(|abs| c.abs = abs),
            gcs::Config::load_from_env(GCS_DESC, env).map(|gcs| c.gcs = gcs),
            s3::Config::load_from_env(S3_DESC, env).map(|s3| c.s3 = s3),
            swift::Config::load_from_env(SWIFT_DESC, env).map(|swift| c.swift = swift),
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
}
