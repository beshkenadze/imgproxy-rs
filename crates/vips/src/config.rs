use std::sync::{PoisonError, RwLock};

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

use crate::webp_preset::{WEBP_PRESETS, WebpPreset};
use crate::{ffi, gbool};

static IMGPROXY_JPEG_PROGRESSIVE: env::Bool = env::bool("IMGPROXY_JPEG_PROGRESSIVE");
static IMGPROXY_PNG_INTERLACED: env::Bool = env::bool("IMGPROXY_PNG_INTERLACED");
static IMGPROXY_PNG_QUANTIZE: env::Bool = env::bool("IMGPROXY_PNG_QUANTIZE");
static IMGPROXY_PNG_QUANTIZATION_COLORS: env::Int = env::int("IMGPROXY_PNG_QUANTIZATION_COLORS");
static IMGPROXY_WEBP_PRESET: env::Enum<WebpPreset> =
    env::enum_("IMGPROXY_WEBP_PRESET", &WEBP_PRESETS);
static IMGPROXY_AVIF_SPEED: env::Int = env::int("IMGPROXY_AVIF_SPEED");
static IMGPROXY_WEBP_EFFORT: env::Int = env::int("IMGPROXY_WEBP_EFFORT");
static IMGPROXY_JXL_EFFORT: env::Int = env::int("IMGPROXY_JXL_EFFORT");
static IMGPROXY_PNG_UNLIMITED: env::Bool = env::bool("IMGPROXY_PNG_UNLIMITED");
static IMGPROXY_SVG_UNLIMITED: env::Bool = env::bool("IMGPROXY_SVG_UNLIMITED");
static IMGPROXY_TIFF_UNLIMITED: env::Bool = env::bool("IMGPROXY_TIFF_UNLIMITED");
static IMGPROXY_VIPS_LEAK_CHECK: env::Bool = env::bool("IMGPROXY_VIPS_LEAK_CHECK");
static IMGPROXY_VIPS_CACHE_TRACE: env::Bool = env::bool("IMGPROXY_VIPS_CACHE_TRACE");

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Whether to save JPEG as progressive
    pub jpeg_progressive: bool,

    /// Whether to save PNG as interlaced
    pub png_interlaced: bool,
    /// Whether to save PNG with adaptive palette
    pub png_quantize: bool,
    /// Number of colors for adaptive palette
    pub png_quantization_colors: i64,

    /// WebP preset to use when saving WebP images
    pub webp_preset: WebpPreset,

    /// AVIF saving speed
    pub avif_speed: i64,
    /// WebP saving effort
    pub webp_effort: i64,
    /// JPEG XL saving effort
    pub jxl_effort: i64,

    /// Whether to not apply any limits when loading PNG
    pub png_unlimited: bool,
    /// Whether to not apply any limits when loading SVG
    pub svg_unlimited: bool,
    /// Whether to not apply any limits when loading TIFF
    pub tiff_unlimited: bool,

    /// Whether to enable libvips memory leak check
    pub leak_check: bool,
    /// Whether to enable libvips operation cache tracing
    pub cache_trace: bool,
}

const DEFAULT: Config = Config {
    jpeg_progressive: false,
    png_interlaced: false,
    png_quantize: false,
    png_quantization_colors: 256,
    webp_preset: WebpPreset::Default,
    avif_speed: 8,
    webp_effort: 4,
    jxl_effort: 4,
    png_unlimited: false,
    svg_unlimited: false,
    tiff_unlimited: false,
    leak_check: false,
    cache_trace: false,
};

/// Global vips config, set by `init`.
static CONFIG: RwLock<Config> = RwLock::new(DEFAULT);

pub(crate) fn set_global(config: Config) {
    *CONFIG.write().unwrap_or_else(PoisonError::into_inner) = config;
}

fn with_global<T>(f: impl FnOnce(&Config) -> T) -> T {
    f(&CONFIG.read().unwrap_or_else(PoisonError::into_inner))
}

impl Default for Config {
    fn default() -> Self {
        DEFAULT
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_JPEG_PROGRESSIVE.parse(env, &mut c.jpeg_progressive),
            IMGPROXY_PNG_INTERLACED.parse(env, &mut c.png_interlaced),
            IMGPROXY_PNG_QUANTIZE.parse(env, &mut c.png_quantize),
            IMGPROXY_PNG_QUANTIZATION_COLORS.parse(env, &mut c.png_quantization_colors),
            IMGPROXY_AVIF_SPEED.parse(env, &mut c.avif_speed),
            IMGPROXY_WEBP_EFFORT.parse(env, &mut c.webp_effort),
            IMGPROXY_JXL_EFFORT.parse(env, &mut c.jxl_effort),
            IMGPROXY_PNG_UNLIMITED.parse(env, &mut c.png_unlimited),
            IMGPROXY_SVG_UNLIMITED.parse(env, &mut c.svg_unlimited),
            IMGPROXY_TIFF_UNLIMITED.parse(env, &mut c.tiff_unlimited),
            IMGPROXY_WEBP_PRESET.parse(env, &mut c.webp_preset),
            IMGPROXY_VIPS_LEAK_CHECK.parse(env, &mut c.leak_check),
            IMGPROXY_VIPS_CACHE_TRACE.parse(env, &mut c.cache_trace),
        ])?;

        Ok(c)
    }

    /// `env` is unused: nothing here warns. It keeps the signature the same for
    /// every config.
    pub fn validate(&self, _env: &Env) -> Result<()> {
        if !(2..=256).contains(&self.png_quantization_colors) {
            return Err(IMGPROXY_PNG_QUANTIZATION_COLORS.error_range());
        }

        if !(0..=9).contains(&self.avif_speed) {
            return Err(IMGPROXY_AVIF_SPEED.error_range());
        }

        if !(1..=9).contains(&self.jxl_effort) {
            return Err(IMGPROXY_JXL_EFFORT.error_range());
        }

        if !(1..=6).contains(&self.webp_effort) {
            return Err(IMGPROXY_WEBP_EFFORT.error_range());
        }

        Ok(())
    }
}

pub(crate) fn new_load_options(shrink: f64, page: i64, pages: i64) -> ffi::ImgproxyLoadOptions {
    with_global(|c| ffi::ImgproxyLoadOptions {
        Shrink: shrink,
        Thumbnail: 0,
        Page: page as _,
        Pages: pages as _,
        PngUnlimited: gbool(c.png_unlimited),
        SvgUnlimited: gbool(c.svg_unlimited),
        TiffUnlimited: gbool(c.tiff_unlimited),
    })
}

pub(crate) fn new_save_options() -> ffi::ImgproxySaveOptions {
    with_global(|c| ffi::ImgproxySaveOptions {
        JpegProgressive: gbool(c.jpeg_progressive),
        PngInterlaced: gbool(c.png_interlaced),
        PngQuantize: gbool(c.png_quantize),
        PngQuantizationColors: c.png_quantization_colors as _,
        WebpPreset: c.webp_preset.as_raw(),
        WebpEffort: c.webp_effort as _,
        AvifSpeed: c.avif_speed as _,
        JxlEffort: c.jxl_effort as _,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_from_env() {
        let env = Env::from_pairs([
            ("IMGPROXY_JPEG_PROGRESSIVE", "true"),
            ("IMGPROXY_WEBP_PRESET", "drawing"),
            ("IMGPROXY_AVIF_SPEED", "3"),
        ]);

        let c = Config::load_from_env(&env).unwrap();

        assert_eq!(
            c,
            Config {
                jpeg_progressive: true,
                webp_preset: WebpPreset::Drawing,
                avif_speed: 3,
                ..Config::default()
            }
        );
        c.validate(&env).unwrap();
    }

    #[test]
    fn validates_ranges() {
        let env = Env::from_pairs::<&str, &str>([]);
        let check = |name: &str, change: fn(&mut Config, i64), ok: [i64; 2], bad: [i64; 2]| {
            for value in ok {
                let mut c = Config::default();
                change(&mut c, value);
                c.validate(&env).unwrap();
            }
            for value in bad {
                let mut c = Config::default();
                change(&mut c, value);
                let err = c.validate(&env).unwrap_err().to_string();
                assert_eq!(
                    err,
                    format!(
                        "invalid {name} value (format: int): out of range, \
                         see https://docs.imgproxy.net/configuration/options#{name}"
                    )
                );
            }
        };

        check(
            "IMGPROXY_PNG_QUANTIZATION_COLORS",
            |c, v| c.png_quantization_colors = v,
            [2, 256],
            [1, 257],
        );
        check(
            "IMGPROXY_AVIF_SPEED",
            |c, v| c.avif_speed = v,
            [0, 9],
            [-1, 10],
        );
        check(
            "IMGPROXY_JXL_EFFORT",
            |c, v| c.jxl_effort = v,
            [1, 9],
            [0, 10],
        );
        check(
            "IMGPROXY_WEBP_EFFORT",
            |c, v| c.webp_effort = v,
            [1, 6],
            [0, 7],
        );
    }
}
