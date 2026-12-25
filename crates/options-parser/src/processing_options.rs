use std::slice;

use imgproxy_base::errctx::Result;
use imgproxy_base::imath;
use imgproxy_clientfeatures::Features;
use imgproxy_options::{Options, keys};
use imgproxy_processing::RESIZE_TYPES;

use crate::Parser;
use crate::apply::*;
use crate::errors::{new_forbidden_option_error, new_invalid_url_error, new_unknown_option_error};
use crate::parse::*;
use crate::url_options::{UrlOption, parse_url_options};

const DEFAULT_PRESET: &str = "default";

impl Parser {
    fn apply_url_option(
        &self,
        o: &Options,
        name: &str,
        args: &[String],
        used_presets: &[&str],
    ) -> Result<()> {
        let main = &o.main();

        match name {
            "resize" | "rs" => apply_resize_option(o, args),
            "size" | "s" => apply_size_option(o, args),
            "resizing_type" | "rt" => apply_resizing_type_option(o, args),
            "width" | "w" => parse_positive_int(o, keys::WIDTH, args),
            "height" | "h" => parse_positive_int(o, keys::HEIGHT, args),
            "min-width" | "mw" => parse_positive_int(o, keys::MIN_WIDTH, args),
            "min-height" | "mh" => parse_positive_int(o, keys::MIN_HEIGHT, args),
            "zoom" | "z" => apply_zoom_option(o, args),
            "dpr" => parse_positive_non_zero_float(o, keys::DPR, args),
            "enlarge" | "el" => parse_bool(o, keys::ENLARGE, args),
            "extend" | "ex" => parse_extend(o, keys::PREFIX_EXTEND, args),
            "extend_aspect_ratio" | "extend_ar" | "exar" => {
                parse_extend(o, keys::PREFIX_EXTEND_ASPECT_RATIO, args)
            }
            "gravity" | "g" => apply_gravity_option(o, args),
            "crop" | "c" => apply_crop_option(o, args),
            "trim" | "t" => apply_trim_option(o, args),
            "padding" | "pd" => apply_padding_option(o, args),
            "auto_rotate" | "ar" => parse_bool(o, keys::AUTO_ROTATE, args),
            "rotate" | "rot" => apply_rotate_option(o, args),
            "flip" | "fl" => apply_flip_option(o, args),
            "background" | "bg" => apply_background_option(o, args),
            "blur" | "bl" => parse_positive_float(o, keys::BLUR, args),
            "sharpen" | "sh" => parse_positive_float(o, keys::SHARPEN, args),
            "pixelate" | "pix" => parse_positive_int(o, keys::PIXELATE, args),
            "watermark" | "wm" => apply_watermark_option(o, args),
            "strip_metadata" | "sm" => parse_bool(main, keys::STRIP_METADATA, args),
            "keep_copyright" | "kcr" => parse_bool(main, keys::KEEP_COPYRIGHT, args),
            "strip_color_profile" | "scp" => parse_bool(main, keys::STRIP_COLOR_PROFILE, args),
            "preserve_hdr" | "ph" => parse_bool(main, keys::PRESERVE_HDR, args),
            "enforce_thumbnail" | "eth" => parse_bool(main, keys::ENFORCE_THUMBNAIL, args),
            // Saving options
            "quality" | "q" => parse_quality_int(main, keys::QUALITY, args),
            "format_quality" | "fq" => apply_format_quality_option(main, args),
            "max_bytes" | "mb" => parse_positive_int(main, keys::MAX_BYTES, args),
            "format" | "f" | "ext" => apply_format_option(main, args),
            // Handling options
            "skip_processing" | "skp" => apply_skip_processing_formats_option(main, args),
            "raw" => parse_bool(main, keys::RAW, args),
            "cachebuster" | "cb" => apply_cache_buster_option(main, args),
            "expires" | "exp" => apply_expires_option(main, args),
            "filename" | "fn" => apply_filename_option(main, args),
            "return_attachment" | "att" => parse_bool(main, keys::RETURN_ATTACHMENT, args),
            // Presets
            "preset" | "pr" => self.apply_preset_option(o, args, used_presets),
            // Security
            "max_src_resolution" | "msr" => self.apply_max_src_resolution_option(o, args),
            "max_src_file_size" | "msfs" => self.apply_max_src_file_size_option(o, args),
            "max_animation_frames" | "maf" => self.apply_max_animation_frames_option(main, args),
            "max_animation_frame_resolution" | "mafr" => {
                self.apply_max_animation_frame_resolution_option(main, args)
            }
            "max_result_dimension" | "mrd" => self.apply_max_result_dimension_option(main, args),
            _ => Err(new_unknown_option_error("processing", name)),
        }
    }

    pub(crate) fn apply_url_options(
        &self,
        o: &Options,
        opts: &[UrlOption],
        allow_all: bool,
        used_presets: &[&str],
    ) -> Result<()> {
        let allowed = &self.config.allowed_processing_options;
        let allow_all = allow_all || allowed.is_empty();

        for opt in opts {
            if !allow_all && !allowed.contains(&opt.name) {
                return Err(new_forbidden_option_error("processing", &opt.name));
            }

            self.apply_url_option(o, &opt.name, &opt.args, used_presets)?;
        }

        Ok(())
    }

    fn default_processing_options(&self, features: Option<&Features>) -> Result<Options> {
        let o = Options::new();

        if let Some(f) = features {
            for (key, enabled) in [
                (keys::PREFER_WEBP, f.prefer_webp || f.enforce_webp),
                (keys::ENFORCE_WEBP, f.enforce_webp),
                (keys::PREFER_AVIF, f.prefer_avif || f.enforce_avif),
                (keys::ENFORCE_AVIF, f.enforce_avif),
                (keys::PREFER_JXL, f.prefer_jxl || f.enforce_jxl),
                (keys::ENFORCE_JXL, f.enforce_jxl),
            ] {
                if enabled {
                    o.set(key, true);
                }
            }

            let mut dpr = 1.0;

            if f.client_hints_dpr > 0.0 {
                o.set(keys::DPR, f.client_hints_dpr);
                dpr = f.client_hints_dpr;
            }

            if f.client_hints_width > 0 {
                o.set(keys::WIDTH, imath::shrink(f.client_hints_width, dpr));
            }
        }

        if self.presets.contains_key(DEFAULT_PRESET) {
            self.apply_preset_option(&o, &[DEFAULT_PRESET.to_owned()], &[])?;
        }

        Ok(o)
    }

    /// Parses the request path, without the signature, into the processing
    /// options and the source image URL.
    pub fn parse_path(&self, path: &str, features: Option<&Features>) -> Result<(Options, String)> {
        if path.is_empty() || path == "/" {
            return Err(new_invalid_url_error(format!("invalid path: {path}")));
        }

        let parts: Vec<&str> = path.strip_prefix('/').unwrap_or(path).split('/').collect();

        if self.config.only_presets {
            self.parse_path_presets(&parts, features)
        } else {
            self.parse_path_options(&parts, features)
        }
    }

    fn parse_path_options(
        &self,
        parts: &[&str],
        features: Option<&Features>,
    ) -> Result<(Options, String)> {
        if RESIZE_TYPES.iter().any(|(name, _)| *name == parts[0]) {
            return Err(new_invalid_url_error(
                "It looks like you're using the deprecated basic URL format",
            ));
        }

        let o = self.default_processing_options(features)?;

        let (opts, url_parts) = parse_url_options(parts, &self.config.arguments_separator);
        self.apply_url_options(&o, &opts, false, &[])?;

        self.parse_url(o, url_parts)
    }

    fn parse_path_presets(
        &self,
        parts: &[&str],
        features: Option<&Features>,
    ) -> Result<(Options, String)> {
        let o = self.default_processing_options(features)?;

        let presets: Vec<String> = parts[0]
            .split(&self.config.arguments_separator)
            .map(str::to_owned)
            .collect();
        self.apply_preset_option(&o, &presets, &[])?;

        self.parse_url(o, &parts[1..])
    }

    fn parse_url(&self, o: Options, url_parts: &[&str]) -> Result<(Options, String)> {
        let (url, extension) = self.decode_url(url_parts)?;

        if !extension.is_empty() && !o.get_bool(keys::RAW, false) {
            apply_format_option(&o, slice::from_ref(&extension))?;
        }

        Ok((o, url))
    }
}
