use imgproxy_env::{self as env, Env};

static IMGPROXY_WATERMARK_DATA: env::String = env::string("IMGPROXY_WATERMARK_DATA");
static IMGPROXY_WATERMARK_PATH: env::ExistingFilePath =
    env::existing_file_path("IMGPROXY_WATERMARK_PATH");
static IMGPROXY_WATERMARK_URL: env::String = env::string("IMGPROXY_WATERMARK_URL");

static IMGPROXY_FALLBACK_IMAGE_DATA: env::String = env::string("IMGPROXY_FALLBACK_IMAGE_DATA");
static IMGPROXY_FALLBACK_IMAGE_PATH: env::ExistingFilePath =
    env::existing_file_path("IMGPROXY_FALLBACK_IMAGE_PATH");
static IMGPROXY_FALLBACK_IMAGE_URL: env::String = env::string("IMGPROXY_FALLBACK_IMAGE_URL");

/// Where the image comes from. The first value that is not empty wins, in the
/// order of the fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StaticConfig {
    pub base64_data: String,
    pub path: String,
    pub url: String,
}

// Go ignores the errors of these variables: a path to a missing file counts as
// not set. So the loaders have nothing to return.
impl StaticConfig {
    pub fn load_watermark_from_env(env: &Env) -> Self {
        let mut c = Self::default();

        let _ = IMGPROXY_WATERMARK_DATA.parse(env, &mut c.base64_data);
        let _ = IMGPROXY_WATERMARK_PATH.parse(env, &mut c.path);
        let _ = IMGPROXY_WATERMARK_URL.parse(env, &mut c.url);

        c
    }

    pub fn load_fallback_from_env(env: &Env) -> Self {
        let mut c = Self::default();

        let _ = IMGPROXY_FALLBACK_IMAGE_DATA.parse(env, &mut c.base64_data);
        let _ = IMGPROXY_FALLBACK_IMAGE_PATH.parse(env, &mut c.path);
        let _ = IMGPROXY_FALLBACK_IMAGE_URL.parse(env, &mut c.url);

        c
    }
}
