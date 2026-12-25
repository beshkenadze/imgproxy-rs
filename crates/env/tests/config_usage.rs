//! Real Go configs written against the API: this checks that the descriptors
//! work in statics, in descriptor structs and with borrowed config fields.

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};
use regex::Regex;

mod security {
    use super::*;

    static IMGPROXY_ALLOWED_SOURCES: env::UrlPatterns =
        env::url_patterns("IMGPROXY_ALLOWED_SOURCES");
    static IMGPROXY_KEY: env::HexSlice = env::hex_slice("IMGPROXY_KEY");
    static IMGPROXY_SALT: env::HexSlice = env::hex_slice("IMGPROXY_SALT");
    static IMGPROXY_SIGNATURE_SIZE: env::Int = env::int("IMGPROXY_SIGNATURE_SIZE");
    static IMGPROXY_MAX_SRC_RESOLUTION: env::Int = env::mega_int("IMGPROXY_MAX_SRC_RESOLUTION");

    #[derive(Debug)]
    pub struct Config {
        pub allowed_sources: Vec<Regex>,
        pub keys: Vec<Vec<u8>>,
        pub salts: Vec<Vec<u8>>,
        pub signature_size: i64,
        pub max_src_resolution: i64,
    }

    impl Default for Config {
        fn default() -> Self {
            Self {
                allowed_sources: Vec::new(),
                keys: Vec::new(),
                salts: Vec::new(),
                signature_size: 32,
                max_src_resolution: 50_000_000,
            }
        }
    }

    impl Config {
        pub fn load_from_env(env: &Env) -> Result<Self> {
            let mut c = Self::default();

            env::join([
                IMGPROXY_ALLOWED_SOURCES.parse(env, &mut c.allowed_sources),
                IMGPROXY_SIGNATURE_SIZE.parse(env, &mut c.signature_size),
                IMGPROXY_MAX_SRC_RESOLUTION.parse(env, &mut c.max_src_resolution),
                IMGPROXY_KEY.parse(env, &mut c.keys),
                IMGPROXY_SALT.parse(env, &mut c.salts),
            ])?;

            Ok(c)
        }

        pub fn validate(&self, env: &Env) -> Result<()> {
            if self.max_src_resolution <= 0 {
                return Err(IMGPROXY_MAX_SRC_RESOLUTION.error_zero_or_negative());
            }

            if self.keys.len() != self.salts.len() {
                return Err(Error::text(format!(
                    "number of keys and number of salts should be equal. Keys: {}, salts: {}",
                    self.keys.len(),
                    self.salts.len(),
                )));
            }

            if self.keys.is_empty() {
                IMGPROXY_KEY.warn(env, "No keys defined, signature checking is disabled");
            }

            if !(1..=32).contains(&self.signature_size) {
                return Err(IMGPROXY_SIGNATURE_SIZE.errorf("invalid size"));
            }

            Ok(())
        }
    }
}

#[test]
fn security_config() {
    let env = Env::from_pairs([
        ("IMGPROXY_ALLOWED_SOURCES", "s3://*,http://x/"),
        ("IMGPROXY_MAX_SRC_RESOLUTION", "16.8"),
        ("IMGPROXY_SIGNATURE_SIZE", "40"),
    ]);
    let c = security::Config::load_from_env(&env).unwrap();

    assert_eq!(c.allowed_sources.len(), 2);
    assert_eq!(c.max_src_resolution, 16_800_000);
    assert!(
        c.validate(&env)
            .unwrap_err()
            .to_string()
            .contains("invalid size")
    );
}

#[test]
fn load_from_env_reports_all_errors() {
    let env = Env::from_pairs([("IMGPROXY_KEY", "xyz"), ("IMGPROXY_SIGNATURE_SIZE", "big")]);
    let err = security::Config::load_from_env(&env)
        .unwrap_err()
        .to_string();

    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("invalid IMGPROXY_SIGNATURE_SIZE value"));
    assert!(lines[1].starts_with("invalid IMGPROXY_KEY value"));
}

#[derive(Clone, Debug, PartialEq)]
enum WebpPreset {
    Default,
    Photo,
}

#[test]
fn enum_config() {
    static WEBP_PRESETS: [(&str, WebpPreset); 2] = [
        ("default", WebpPreset::Default),
        ("photo", WebpPreset::Photo),
    ];
    static IMGPROXY_WEBP_PRESET: env::Enum<WebpPreset> =
        env::enum_("IMGPROXY_WEBP_PRESET", &WEBP_PRESETS);

    let mut preset = WebpPreset::Default;
    IMGPROXY_WEBP_PRESET
        .parse(
            &Env::from_pairs([("IMGPROXY_WEBP_PRESET", "photo")]),
            &mut preset,
        )
        .unwrap();
    assert_eq!(preset, WebpPreset::Photo);
}

#[derive(Clone, Copy)]
struct ConfigDesc {
    name: env::String,
    timeout: env::Duration,
    allowed_buckets: env::StringSlice,
}

#[test]
fn descriptor_struct_with_a_missing_descriptor() {
    static DESC: ConfigDesc = ConfigDesc {
        name: env::string("IMGPROXY_ABS_NAME"),
        timeout: env::duration("IMGPROXY_ABS_TIMEOUT"),
        allowed_buckets: env::StringSlice::none(),
    };

    let env = Env::from_pairs([("IMGPROXY_ABS_NAME", "acc"), ("IMGPROXY_ABS_TIMEOUT", "-1")]);
    let desc = DESC;
    let (mut name, mut timeout, mut buckets) =
        (String::new(), time::Duration::ZERO, vec!["kept".to_owned()]);
    env::join([
        desc.name.parse(&env, &mut name),
        desc.timeout.parse(&env, &mut timeout),
        desc.allowed_buckets.parse(&env, &mut buckets),
    ])
    .unwrap();

    assert_eq!(name, "acc");
    assert!(timeout.is_negative());
    assert_eq!(buckets, ["kept"]);
}
