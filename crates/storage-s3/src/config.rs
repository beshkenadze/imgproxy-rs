use std::collections::HashMap;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

/// The environment variables of the storage.
#[derive(Clone, Copy, Default)]
pub struct ConfigDesc {
    pub region: env::String,
    pub endpoint: env::String,
    pub endpoint_use_path_style: env::Bool,
    pub assume_role_arn: env::String,
    pub assume_role_external_id: env::String,
    pub decryption_client_enabled: env::Bool,
    pub allowed_buckets: env::StringSlice,
    pub denied_buckets: env::StringSlice,
    pub access_points: env::StringMap,
}

#[derive(Clone)]
pub struct Config {
    /// The AWS region.
    pub region: String,
    /// A custom endpoint. `http://` is added to one without a scheme.
    pub endpoint: String,
    /// Puts the bucket into the path of the URL. Only for a custom endpoint.
    pub endpoint_use_path_style: bool,
    /// The role to assume.
    pub assume_role_arn: String,
    pub assume_role_external_id: String,
    /// Decrypts the objects that the S3 encryption client wrote.
    pub decryption_client_enabled: bool,
    pub allowed_buckets: Vec<String>,
    pub denied_buckets: Vec<String>,
    /// The ARNs of access points by the names of buckets.
    pub access_points: HashMap<String, String>,
    desc: ConfigDesc,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            region: String::new(),
            endpoint: String::new(),
            endpoint_use_path_style: true,
            assume_role_arn: String::new(),
            assume_role_external_id: String::new(),
            decryption_client_enabled: false,
            allowed_buckets: Vec::new(),
            denied_buckets: Vec::new(),
            access_points: HashMap::new(),
            desc: ConfigDesc::default(),
        }
    }
}

impl Config {
    pub fn load_from_env(desc: ConfigDesc, env: &Env) -> Result<Self> {
        let mut c = Self {
            desc,
            ..Self::default()
        };

        env::join([
            desc.region.parse(env, &mut c.region),
            desc.endpoint.parse(env, &mut c.endpoint),
            desc.endpoint_use_path_style
                .parse(env, &mut c.endpoint_use_path_style),
            desc.assume_role_arn.parse(env, &mut c.assume_role_arn),
            desc.assume_role_external_id
                .parse(env, &mut c.assume_role_external_id),
            desc.decryption_client_enabled
                .parse(env, &mut c.decryption_client_enabled),
            desc.allowed_buckets.parse(env, &mut c.allowed_buckets),
            desc.denied_buckets.parse(env, &mut c.denied_buckets),
            desc.access_points.parse(env, &mut c.access_points),
        ])?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        match self.access_points.iter().find(|(_, arn)| arn.is_empty()) {
            Some((name, _)) => Err(self
                .desc
                .access_points
                .errorf(format_args!("access point {name:?} ARN is empty"))),
            None => Ok(()),
        }
    }
}
