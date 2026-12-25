use std::collections::HashMap;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_imagetype::Type;
use imgproxy_processing_svg as svg;
use imgproxy_vips as vips;

static IMGPROXY_PREFERRED_FORMATS: env::ImageTypes = env::image_types("IMGPROXY_PREFERRED_FORMATS");
static IMGPROXY_SKIP_PROCESSING_FORMATS: env::ImageTypes =
    env::image_types("IMGPROXY_SKIP_PROCESSING_FORMATS");
static IMGPROXY_WATERMARK_OPACITY: env::Float = env::float("IMGPROXY_WATERMARK_OPACITY");
static IMGPROXY_DISABLE_SHRINK_ON_LOAD: env::Bool = env::bool("IMGPROXY_DISABLE_SHRINK_ON_LOAD");
static IMGPROXY_USE_LINEAR_COLORSPACE: env::Bool = env::bool("IMGPROXY_USE_LINEAR_COLORSPACE");
static IMGPROXY_ALWAYS_RASTERIZE_SVG: env::Bool = env::bool("IMGPROXY_ALWAYS_RASTERIZE_SVG");
static IMGPROXY_QUALITY: env::Int = env::int("IMGPROXY_QUALITY");
static IMGPROXY_FORMAT_QUALITY: env::ImageTypesQuality =
    env::image_types_quality("IMGPROXY_FORMAT_QUALITY");
static IMGPROXY_STRIP_METADATA: env::Bool = env::bool("IMGPROXY_STRIP_METADATA");
static IMGPROXY_KEEP_COPYRIGHT: env::Bool = env::bool("IMGPROXY_KEEP_COPYRIGHT");
static IMGPROXY_STRIP_COLOR_PROFILE: env::Bool = env::bool("IMGPROXY_STRIP_COLOR_PROFILE");
static IMGPROXY_AUTO_ROTATE: env::Bool = env::bool("IMGPROXY_AUTO_ROTATE");
static IMGPROXY_ENFORCE_THUMBNAIL: env::Bool = env::bool("IMGPROXY_ENFORCE_THUMBNAIL");
static IMGPROXY_PRESERVE_HDR: env::Bool = env::bool("IMGPROXY_PRESERVE_HDR");

#[derive(Clone, Debug)]
pub struct Config {
    pub preferred_formats: Vec<Type>,
    pub skip_processing_formats: Vec<Type>,
    pub watermark_opacity: f64,
    pub disable_shrink_on_load: bool,
    pub use_linear_colorspace: bool,
    pub always_rasterize_svg: bool,
    pub quality: i64,
    pub format_quality: HashMap<Type, i64>,
    pub strip_metadata: bool,
    pub keep_copyright: bool,
    pub strip_color_profile: bool,
    pub auto_rotate: bool,
    pub enforce_thumbnail: bool,
    pub preserve_hdr: bool,

    pub svg: svg::Config,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            preferred_formats: vec![Type::Jpeg, Type::Png, Type::Gif],
            skip_processing_formats: Vec::new(),
            watermark_opacity: 1.0,
            disable_shrink_on_load: false,
            use_linear_colorspace: false,
            always_rasterize_svg: false,
            quality: 80,
            format_quality: HashMap::from([(Type::Webp, 79), (Type::Avif, 63), (Type::Jxl, 77)]),
            strip_metadata: true,
            keep_copyright: true,
            strip_color_profile: true,
            auto_rotate: true,
            enforce_thumbnail: false,
            preserve_hdr: false,

            svg: svg::Config::default(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();
        let mut format_quality = HashMap::new();

        let svg = svg::Config::load_from_env(env).map(|svg| c.svg = svg);

        env::join([
            svg,
            IMGPROXY_WATERMARK_OPACITY.parse(env, &mut c.watermark_opacity),
            IMGPROXY_DISABLE_SHRINK_ON_LOAD.parse(env, &mut c.disable_shrink_on_load),
            IMGPROXY_USE_LINEAR_COLORSPACE.parse(env, &mut c.use_linear_colorspace),
            IMGPROXY_ALWAYS_RASTERIZE_SVG.parse(env, &mut c.always_rasterize_svg),
            IMGPROXY_QUALITY.parse(env, &mut c.quality),
            IMGPROXY_FORMAT_QUALITY.parse(env, &mut format_quality),
            IMGPROXY_STRIP_METADATA.parse(env, &mut c.strip_metadata),
            IMGPROXY_KEEP_COPYRIGHT.parse(env, &mut c.keep_copyright),
            IMGPROXY_STRIP_COLOR_PROFILE.parse(env, &mut c.strip_color_profile),
            IMGPROXY_AUTO_ROTATE.parse(env, &mut c.auto_rotate),
            IMGPROXY_ENFORCE_THUMBNAIL.parse(env, &mut c.enforce_thumbnail),
            IMGPROXY_PRESERVE_HDR.parse(env, &mut c.preserve_hdr),
            IMGPROXY_PREFERRED_FORMATS.parse(env, &mut c.preferred_formats),
            IMGPROXY_SKIP_PROCESSING_FORMATS.parse(env, &mut c.skip_processing_formats),
        ])?;

        c.format_quality.extend(format_quality);

        Ok(c)
    }

    /// libvips must be running: the check of the preferred formats asks it
    /// what it can save.
    ///
    /// Go also removes the formats that can't be saved here;
    /// [`Processor::new`](crate::Processor::new) does that, because it owns
    /// the config.
    pub fn validate(&self) -> Result<()> {
        if self.watermark_opacity <= 0.0 || self.watermark_opacity > 1.0 {
            return Err(IMGPROXY_WATERMARK_OPACITY.errorf("must be between 0 and 1"));
        }

        if !(1..=100).contains(&self.quality) {
            return Err(IMGPROXY_QUALITY.errorf("must be between 1 and 100"));
        }

        for (format, quality) in &self.format_quality {
            if !(1..=100).contains(quality) {
                return Err(IMGPROXY_FORMAT_QUALITY
                    .errorf(format_args!("format {format}: must be between 1 and 100")));
            }
        }

        let mut any_supported = false;

        for &format in &self.preferred_formats {
            if vips::supports_save(format) {
                any_supported = true;
            } else {
                tracing::warn!(
                    name = IMGPROXY_PREFERRED_FORMATS.name,
                    %format,
                    "can't be a preferred format as it's saving is not supported"
                );
            }
        }

        if !any_supported {
            return Err(
                IMGPROXY_PREFERRED_FORMATS.errorf("no supported preferred formats specified")
            );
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
            ("IMGPROXY_QUALITY", "50"),
            ("IMGPROXY_FORMAT_QUALITY", "webp=10,png=20"),
            ("IMGPROXY_PREFERRED_FORMATS", "webp,avif"),
            ("IMGPROXY_SANITIZE_SVG", "false"),
        ]);
        let c = Config::load_from_env(&env).unwrap();

        assert_eq!(c.quality, 50);
        assert_eq!(c.preferred_formats, [Type::Webp, Type::Avif]);
        assert!(!c.svg.sanitize);
        assert_eq!(
            c.format_quality,
            HashMap::from([
                (Type::Webp, 10),
                (Type::Png, 20),
                (Type::Avif, 63),
                (Type::Jxl, 77),
            ])
        );
    }

    #[test]
    fn validate() {
        vips::init_for_tests();
        Config::default().validate().unwrap();

        for (change, expected) in [
            (
                (|c| c.watermark_opacity = 0.0) as fn(&mut Config),
                "must be between 0 and 1,",
            ),
            (|c| c.quality = 101, "must be between 1 and 100"),
            (
                |c| c.format_quality = HashMap::from([(Type::Webp, 0)]),
                "format webp: must be between 1 and 100",
            ),
            (
                |c| c.preferred_formats = vec![Type::Svg],
                "no supported preferred formats specified",
            ),
        ] {
            let mut c = Config::default();
            change(&mut c);
            let err = c.validate().unwrap_err().to_string();
            assert!(err.contains(expected), "{err}");
        }
    }
}
