use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

pub use imgproxy_env::UrlReplacement;

pub static IMGPROXY_PRESETS_SEPARATOR: env::String = env::string("IMGPROXY_PRESETS_SEPARATOR");
pub static IMGPROXY_PRESETS: env::StringSlice =
    env::string_slice_sep("IMGPROXY_PRESETS", &IMGPROXY_PRESETS_SEPARATOR);
pub static IMGPROXY_PRESETS_PATH: env::StringSlice =
    env::string_slice_file("IMGPROXY_PRESETS_PATH");
pub static IMGPROXY_ONLY_PRESETS: env::Bool = env::bool("IMGPROXY_ONLY_PRESETS");
pub static IMGPROXY_ALLOWED_PROCESSING_OPTIONS: env::StringSlice =
    env::string_slice("IMGPROXY_ALLOWED_PROCESSING_OPTIONS");
pub static IMGPROXY_ALLOW_SECURITY_OPTIONS: env::Bool =
    env::bool("IMGPROXY_ALLOW_SECURITY_OPTIONS");
pub static IMGPROXY_ARGUMENTS_SEPARATOR: env::String = env::string("IMGPROXY_ARGUMENTS_SEPARATOR");
pub static IMGPROXY_BASE_URL: env::String = env::string("IMGPROXY_BASE_URL");
pub static IMGPROXY_URL_REPLACEMENTS: env::UrlReplacements =
    env::url_replacements("IMGPROXY_URL_REPLACEMENTS");
pub static IMGPROXY_BASE64_URL_INCLUDES_FILENAME: env::Bool =
    env::bool("IMGPROXY_BASE64_URL_INCLUDES_FILENAME");

#[derive(Clone, Debug)]
pub struct Config {
    /// `name=option:arg/option:arg` strings.
    pub presets: Vec<String>,
    /// The path holds preset names instead of processing options.
    pub only_presets: bool,

    /// Empty allows all processing options.
    pub allowed_processing_options: Vec<String>,
    pub allow_security_options: bool,

    pub arguments_separator: String,
    /// Prepended to source URLs that do not start with it.
    pub base_url: String,
    pub url_replacements: Vec<UrlReplacement>,
    pub base64_url_includes_filename: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            presets: Vec::new(),
            only_presets: false,
            allowed_processing_options: Vec::new(),
            allow_security_options: false,
            arguments_separator: ":".to_owned(),
            base_url: String::new(),
            url_replacements: Vec::new(),
            base64_url_includes_filename: false,
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();
        let mut presets_from_file = Vec::new();

        env::join([
            IMGPROXY_ONLY_PRESETS.parse(env, &mut c.only_presets),
            IMGPROXY_PRESETS.parse(env, &mut c.presets),
            IMGPROXY_PRESETS_PATH.parse(env, &mut presets_from_file),
            IMGPROXY_ALLOWED_PROCESSING_OPTIONS.parse(env, &mut c.allowed_processing_options),
            IMGPROXY_ALLOW_SECURITY_OPTIONS.parse(env, &mut c.allow_security_options),
            IMGPROXY_ARGUMENTS_SEPARATOR.parse(env, &mut c.arguments_separator),
            IMGPROXY_BASE_URL.parse(env, &mut c.base_url),
            IMGPROXY_BASE64_URL_INCLUDES_FILENAME.parse(env, &mut c.base64_url_includes_filename),
            IMGPROXY_URL_REPLACEMENTS.parse(env, &mut c.url_replacements),
        ])?;

        c.presets.append(&mut presets_from_file);

        Ok(c)
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        if self.arguments_separator.is_empty() {
            return Err(IMGPROXY_ARGUMENTS_SEPARATOR.error_empty());
        }

        Ok(())
    }
}
