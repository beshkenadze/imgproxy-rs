//! Port of the Go `storage/s3` package.

mod config;
mod decrypt;
mod error;
mod reader;

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_config::sts::AssumeRoleProvider;
use aws_credential_types::provider::SharedCredentialsProvider;
use aws_sdk_s3::config::Region;
use aws_types::SdkConfig;
use imgproxy_aws::parse_bool;
use imgproxy_base::errctx::Result;
use imgproxy_env::Env;

use decrypt::Decryptor;

pub use config::{Config, ConfigDesc};

const DEFAULT_REGION: &str = "us-west-1";
const ASSUMED_ROLE_DURATION: Duration = Duration::from_secs(15 * 60);

pub struct Storage {
    config: Config,
    factory: ClientFactory,
    default_client: Arc<Client>,
    clients: RwLock<Clients>,
}

#[derive(Default)]
struct Clients {
    by_region: HashMap<String, Arc<Client>>,
    by_bucket: HashMap<String, Arc<Client>>,
}

struct Client {
    s3: aws_sdk_s3::Client,
    decryptor: Option<Decryptor>,
}

/// Makes the clients, which differ only in the region.
struct ClientFactory {
    s3: aws_sdk_s3::config::Builder,
    kms: aws_sdk_kms::config::Builder,
    /// The client that loads instruction files, if the decryption is enabled.
    instructions: Option<aws_sdk_s3::Client>,
}

impl ClientFactory {
    fn create(&self, region: &str) -> Arc<Client> {
        let region = Region::new(region.to_owned());

        let decryptor = self.instructions.clone().map(|instructions| {
            let options = self.kms.clone().region(region.clone());
            let kms = aws_sdk_kms::Client::from_conf(options.build());
            Decryptor::new(kms, instructions)
        });

        Arc::new(Client {
            s3: aws_sdk_s3::Client::from_conf(self.s3.clone().region(region).build()),
            decryptor,
        })
    }
}

impl Storage {
    /// Go loads the credentials with a client of its own, so `client` sends only
    /// the requests to S3, KMS and STS.
    pub async fn new(config: &Config, client: reqwest::Client, env: &Env) -> Result<Self> {
        config.validate()?;

        let default_config = imgproxy_aws::load_config(env)
            .await
            .map_err(|err| err.with_prefix("can't load AWS S3 config"))?;

        let mut aws_config = imgproxy_aws::with_client(&default_config, client);

        let region = match config.region.as_str() {
            "" => aws_config.region().map_or(DEFAULT_REGION, AsRef::as_ref),
            region => region,
        }
        .to_owned();
        aws_config = aws_config
            .to_builder()
            .region(Region::new(region.clone()))
            .build();

        if !config.assume_role_arn.is_empty() {
            aws_config = assume_role(config, aws_config).await;
        }

        let mut s3 = s3_options(&aws_config, env)?;
        if !config.endpoint.is_empty() {
            let endpoint = &config.endpoint;
            let has_scheme = endpoint.starts_with("http://") || endpoint.starts_with("https://");

            s3 = s3
                .endpoint_url(if has_scheme {
                    endpoint.clone()
                } else {
                    format!("http://{endpoint}")
                })
                .force_path_style(config.endpoint_use_path_style);
        }

        let kms = aws_sdk_kms::config::Builder::from(&aws_config);

        let instructions = if config.decryption_client_enabled {
            let options = s3_options(&default_config, env)?;
            Some(aws_sdk_s3::Client::from_conf(options.build()))
        } else {
            None
        };

        let factory = ClientFactory {
            s3,
            kms,
            instructions,
        };
        let default_client = factory.create(&region);

        Ok(Self {
            config: config.clone(),
            factory,
            clients: RwLock::new(Clients {
                by_region: HashMap::from([(region, default_client.clone())]),
                ..Clients::default()
            }),
            default_client,
        })
    }

    fn bucket_client(&self, bucket: &str) -> Arc<Client> {
        self.clients
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .by_bucket
            .get(bucket)
            .unwrap_or(&self.default_client)
            .clone()
    }

    fn create_bucket_client(&self, bucket: &str, region: &str) -> Arc<Client> {
        let mut clients = self.clients.write().unwrap_or_else(PoisonError::into_inner);

        // Another request could have done it already.
        if let Some(client) = clients.by_bucket.get(bucket) {
            return client.clone();
        }

        let client = clients
            .by_region
            .entry(region.to_owned())
            .or_insert_with(|| self.factory.create(region))
            .clone();
        clients.by_bucket.insert(bucket.to_owned(), client.clone());

        client
    }
}

/// The options that Go reads from the environment and the config by itself.
fn s3_options(conf: &SdkConfig, env: &Env) -> Result<aws_sdk_s3::config::Builder> {
    let mut options = aws_sdk_s3::config::Builder::from(conf);

    if let Some(v) = parse_bool(env, "AWS_S3_USE_ARN_REGION")? {
        options = options.use_arn_region(v);
    }
    if let Some(v) = parse_bool(env, "AWS_S3_DISABLE_MULTIREGION_ACCESS_POINTS")? {
        options = options.disable_multi_region_access_points(v);
    }
    if let Some(v) = parse_bool(env, "AWS_S3_DISABLE_EXPRESS_SESSION_AUTH")? {
        options = options.disable_s3_express_session_auth(v);
    }

    Ok(options)
}

async fn assume_role(config: &Config, conf: SdkConfig) -> SdkConfig {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut provider = AssumeRoleProvider::builder(&config.assume_role_arn)
        .session_name(format!("aws-go-sdk-{}", now.as_nanos()))
        .session_length(ASSUMED_ROLE_DURATION)
        .configure(&conf);
    if !config.assume_role_external_id.is_empty() {
        provider = provider.external_id(&config.assume_role_external_id);
    }

    // The identity cache of the config keeps the credentials.
    conf.to_builder()
        .credentials_provider(SharedCredentialsProvider::new(provider.build().await))
        .build()
}
