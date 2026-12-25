use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::{self as env, Env};
use regex::Regex;

pub static IMGPROXY_ALLOWED_SOURCES: env::UrlPatterns =
    env::url_patterns("IMGPROXY_ALLOWED_SOURCES");
pub static IMGPROXY_KEY: env::HexSlice = env::hex_slice("IMGPROXY_KEY");
pub static IMGPROXY_SALT: env::HexSlice = env::hex_slice("IMGPROXY_SALT");
pub static IMGPROXY_SIGNATURE_SIZE: env::Int = env::int("IMGPROXY_SIGNATURE_SIZE");
pub static IMGPROXY_TRUSTED_SIGNATURES: env::StringSlice =
    env::string_slice("IMGPROXY_TRUSTED_SIGNATURES");

pub static IMGPROXY_MAX_SRC_RESOLUTION: env::Int = env::mega_int("IMGPROXY_MAX_SRC_RESOLUTION");
pub static IMGPROXY_MAX_SRC_FILE_SIZE: env::Int = env::int("IMGPROXY_MAX_SRC_FILE_SIZE");
pub static IMGPROXY_MAX_ANIMATION_FRAMES: env::Int = env::int("IMGPROXY_MAX_ANIMATION_FRAMES");
pub static IMGPROXY_MAX_ANIMATION_FRAME_RESOLUTION: env::Int =
    env::mega_int("IMGPROXY_MAX_ANIMATION_FRAME_RESOLUTION");
pub static IMGPROXY_MAX_RESULT_DIMENSION: env::Int = env::int("IMGPROXY_MAX_RESULT_DIMENSION");

#[derive(Clone, Debug)]
pub struct Config {
    /// Allowed source URL patterns; empty allows all.
    pub allowed_sources: Vec<Regex>,
    pub keys: Vec<Vec<u8>>,
    pub salts: Vec<Vec<u8>>,
    /// Size of the HMAC signature in bytes.
    pub signature_size: i64,
    pub trusted_signatures: Vec<String>,

    pub max_src_resolution: i64,
    pub max_src_file_size: i64,
    pub max_animation_frames: i64,
    pub max_animation_frame_resolution: i64,
    pub max_result_dimension: i64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allowed_sources: Vec::new(),
            keys: Vec::new(),
            salts: Vec::new(),
            signature_size: 32,
            trusted_signatures: Vec::new(),

            max_src_resolution: 50_000_000,
            max_src_file_size: 0,
            max_animation_frames: 1,
            max_animation_frame_resolution: 0,
            max_result_dimension: 0,
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_ALLOWED_SOURCES.parse(env, &mut c.allowed_sources),
            IMGPROXY_SIGNATURE_SIZE.parse(env, &mut c.signature_size),
            IMGPROXY_TRUSTED_SIGNATURES.parse(env, &mut c.trusted_signatures),
            IMGPROXY_MAX_SRC_RESOLUTION.parse(env, &mut c.max_src_resolution),
            IMGPROXY_MAX_SRC_FILE_SIZE.parse(env, &mut c.max_src_file_size),
            IMGPROXY_MAX_ANIMATION_FRAMES.parse(env, &mut c.max_animation_frames),
            IMGPROXY_MAX_ANIMATION_FRAME_RESOLUTION
                .parse(env, &mut c.max_animation_frame_resolution),
            IMGPROXY_MAX_RESULT_DIMENSION.parse(env, &mut c.max_result_dimension),
            IMGPROXY_KEY.parse(env, &mut c.keys),
            IMGPROXY_SALT.parse(env, &mut c.salts),
        ])?;

        Ok(c)
    }

    /// `env` is only used to show the raw values in warnings.
    pub fn validate(&self, env: &Env) -> Result<()> {
        if self.max_src_resolution <= 0 {
            return Err(IMGPROXY_MAX_SRC_RESOLUTION.error_zero_or_negative());
        }

        if self.max_src_file_size < 0 {
            return Err(IMGPROXY_MAX_SRC_FILE_SIZE.error_negative());
        }

        if self.max_animation_frames <= 0 {
            return Err(IMGPROXY_MAX_ANIMATION_FRAMES.error_zero_or_negative());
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

        if self.salts.is_empty() {
            IMGPROXY_SALT.warn(env, "No salts defined, signature checking is disabled");
        }

        if !(1..=32).contains(&self.signature_size) {
            return Err(IMGPROXY_SIGNATURE_SIZE.errorf("invalid size"));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_from_env() {
        let env = Env::from_pairs([
            ("IMGPROXY_ALLOWED_SOURCES", "s3://*,http://x/"),
            ("IMGPROXY_KEY", "6b,6c"),
            ("IMGPROXY_SALT", "73,74"),
            ("IMGPROXY_SIGNATURE_SIZE", "8"),
            ("IMGPROXY_TRUSTED_SIGNATURES", "a,b"),
            ("IMGPROXY_MAX_SRC_RESOLUTION", "16.8"),
            ("IMGPROXY_MAX_SRC_FILE_SIZE", "1"),
            ("IMGPROXY_MAX_ANIMATION_FRAMES", "2"),
            ("IMGPROXY_MAX_ANIMATION_FRAME_RESOLUTION", "3"),
            ("IMGPROXY_MAX_RESULT_DIMENSION", "4"),
        ]);
        let c = Config::load_from_env(&env).unwrap();

        assert_eq!(c.allowed_sources.len(), 2);
        assert_eq!(c.keys, [b"k", b"l"]);
        assert_eq!(c.salts, [b"s", b"t"]);
        assert_eq!(c.signature_size, 8);
        assert_eq!(c.trusted_signatures, ["a", "b"]);
        assert_eq!(c.max_src_resolution, 16_800_000);
        assert_eq!(c.max_src_file_size, 1);
        assert_eq!(c.max_animation_frames, 2);
        assert_eq!(c.max_animation_frame_resolution, 3_000_000);
        assert_eq!(c.max_result_dimension, 4);
        c.validate(&env).unwrap();
    }

    #[test]
    fn validate() {
        let env = Env::default();
        Config::default().validate(&env).unwrap();

        type Change = fn(&mut Config);
        let cases: [(Change, &str); 6] = [
            (|c| c.max_src_resolution = 0, "IMGPROXY_MAX_SRC_RESOLUTION"),
            (|c| c.max_src_file_size = -1, "IMGPROXY_MAX_SRC_FILE_SIZE"),
            (
                |c| c.max_animation_frames = 0,
                "IMGPROXY_MAX_ANIMATION_FRAMES",
            ),
            (|c| c.keys = vec![vec![1]], "Keys: 1, salts: 0"),
            (|c| c.signature_size = 0, "invalid size"),
            (|c| c.signature_size = 33, "invalid size"),
        ];
        for (change, expected) in cases {
            let mut c = Config::default();
            change(&mut c);
            let err = c.validate(&env).unwrap_err().to_string();
            assert!(err.contains(expected), "{err}");
        }
    }
}
