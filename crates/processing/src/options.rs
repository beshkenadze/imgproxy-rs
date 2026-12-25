use std::ops::Deref;

use imgproxy_color::Rgb;
use imgproxy_imagetype::Type;
use imgproxy_options::{Options, keys};
use imgproxy_security::Checker;

use crate::gravity::GravityOptions;
use crate::{Config, GravityType, Processor, ResizeType};

/// The options of an image with the defaults from the config. As in Go, it
/// gives access to the methods of [`Options`]; a clone shares the values.
#[derive(Clone)]
pub(crate) struct ProcessingOptions<'a> {
    options: Options,
    config: &'a Config,
    security_checker: &'a Checker,
}

impl Deref for ProcessingOptions<'_> {
    type Target = Options;

    fn deref(&self) -> &Options {
        &self.options
    }
}

impl Processor {
    pub(crate) fn new_processing_options(&self, o: &Options) -> ProcessingOptions<'_> {
        ProcessingOptions {
            options: o.clone(),
            config: &self.config,
            security_checker: &self.security_checker,
        }
    }
}

impl ProcessingOptions<'_> {
    pub(crate) fn width(&self) -> i64 {
        self.get_int(keys::WIDTH, 0)
    }

    pub(crate) fn height(&self) -> i64 {
        self.get_int(keys::HEIGHT, 0)
    }

    pub(crate) fn min_width(&self) -> i64 {
        self.get_int(keys::MIN_WIDTH, 0)
    }

    pub(crate) fn min_height(&self) -> i64 {
        self.get_int(keys::MIN_HEIGHT, 0)
    }

    pub(crate) fn zoom_width(&self) -> f64 {
        self.get_float(keys::ZOOM_WIDTH, 1.0)
    }

    pub(crate) fn zoom_height(&self) -> f64 {
        self.get_float(keys::ZOOM_HEIGHT, 1.0)
    }

    pub(crate) fn dpr(&self) -> f64 {
        self.get_float(keys::DPR, 1.0)
    }

    pub(crate) fn enforce_thumbnail(&self) -> bool {
        self.main()
            .get_bool(keys::ENFORCE_THUMBNAIL, self.config.enforce_thumbnail)
    }

    pub(crate) fn enlarge(&self) -> bool {
        self.get_bool(keys::ENLARGE, false)
    }

    pub(crate) fn gravity(&self) -> GravityOptions {
        GravityOptions::new(self, keys::GRAVITY, GravityType::Center)
    }

    pub(crate) fn extend_enabled(&self) -> bool {
        self.get_bool(keys::EXTEND_ENABLED, false)
    }

    pub(crate) fn extend_gravity(&self) -> GravityOptions {
        GravityOptions::new(self, keys::EXTEND_GRAVITY, GravityType::Center)
    }

    pub(crate) fn extend_aspect_ratio_enabled(&self) -> bool {
        self.get_bool(keys::EXTEND_ASPECT_RATIO_ENABLED, false)
    }

    pub(crate) fn extend_aspect_ratio_gravity(&self) -> GravityOptions {
        GravityOptions::new(self, keys::EXTEND_ASPECT_RATIO_GRAVITY, GravityType::Center)
    }

    pub(crate) fn rotate(&self) -> i64 {
        self.get_int(keys::ROTATE, 0)
    }

    pub(crate) fn flip_horizontal(&self) -> bool {
        self.get_bool(keys::FLIP_HORIZONTAL, false)
    }

    pub(crate) fn flip_vertical(&self) -> bool {
        self.get_bool(keys::FLIP_VERTICAL, false)
    }

    pub(crate) fn auto_rotate(&self) -> bool {
        self.get_bool(keys::AUTO_ROTATE, self.config.auto_rotate)
    }

    pub(crate) fn crop_width(&self) -> f64 {
        self.get_float(keys::CROP_WIDTH, 0.0)
    }

    pub(crate) fn crop_height(&self) -> f64 {
        self.get_float(keys::CROP_HEIGHT, 0.0)
    }

    pub(crate) fn crop_gravity(&self) -> GravityOptions {
        GravityOptions::new(self, keys::CROP_GRAVITY, GravityType::Unknown)
    }

    pub(crate) fn should_flatten(&self) -> bool {
        self.has(keys::BACKGROUND)
    }

    pub(crate) fn padding_top(&self) -> i64 {
        self.get_int(keys::PADDING_TOP, 0)
    }

    pub(crate) fn padding_right(&self) -> i64 {
        self.get_int(keys::PADDING_RIGHT, 0)
    }

    pub(crate) fn padding_bottom(&self) -> i64 {
        self.get_int(keys::PADDING_BOTTOM, 0)
    }

    pub(crate) fn padding_left(&self) -> i64 {
        self.get_int(keys::PADDING_LEFT, 0)
    }

    pub(crate) fn blur(&self) -> f64 {
        self.get_float(keys::BLUR, 0.0)
    }

    pub(crate) fn sharpen(&self) -> f64 {
        self.get_float(keys::SHARPEN, 0.0)
    }

    pub(crate) fn pixelate(&self) -> i64 {
        self.get_int(keys::PIXELATE, 1)
    }

    pub(crate) fn prefer_webp(&self) -> bool {
        self.get_bool(keys::PREFER_WEBP, false)
    }

    pub(crate) fn prefer_avif(&self) -> bool {
        self.get_bool(keys::PREFER_AVIF, false)
    }

    pub(crate) fn prefer_jxl(&self) -> bool {
        self.get_bool(keys::PREFER_JXL, false)
    }

    pub(crate) fn enforce_webp(&self) -> bool {
        self.get_bool(keys::ENFORCE_WEBP, false)
    }

    pub(crate) fn enforce_avif(&self) -> bool {
        self.get_bool(keys::ENFORCE_AVIF, false)
    }

    pub(crate) fn enforce_jxl(&self) -> bool {
        self.get_bool(keys::ENFORCE_JXL, false)
    }

    pub(crate) fn trim_enabled(&self) -> bool {
        self.has(keys::TRIM_THRESHOLD)
    }

    pub(crate) fn trim_threshold(&self) -> f64 {
        self.get_float(keys::TRIM_THRESHOLD, 10.0)
    }

    pub(crate) fn trim_smart(&self) -> bool {
        !self.has(keys::TRIM_COLOR)
    }

    pub(crate) fn trim_equal_hor(&self) -> bool {
        self.get_bool(keys::TRIM_EQUAL_HOR, false)
    }

    pub(crate) fn trim_equal_ver(&self) -> bool {
        self.get_bool(keys::TRIM_EQUAL_VER, false)
    }

    pub(crate) fn watermark_opacity(&self) -> f64 {
        self.get_float(keys::WATERMARK_OPACITY, 0.0)
    }

    pub(crate) fn watermark_x_offset(&self) -> f64 {
        self.get_float(keys::WATERMARK_X_OFFSET, 0.0)
    }

    pub(crate) fn watermark_y_offset(&self) -> f64 {
        self.get_float(keys::WATERMARK_Y_OFFSET, 0.0)
    }

    pub(crate) fn watermark_scale(&self) -> f64 {
        self.get_float(keys::WATERMARK_SCALE, 0.0)
    }

    pub(crate) fn preserve_hdr(&self) -> bool {
        self.main()
            .get_bool(keys::PRESERVE_HDR, self.config.preserve_hdr)
    }

    pub(crate) fn max_bytes(&self) -> i64 {
        self.main().get_int(keys::MAX_BYTES, 0)
    }

    pub(crate) fn strip_metadata(&self) -> bool {
        self.main()
            .get_bool(keys::STRIP_METADATA, self.config.strip_metadata)
    }

    pub(crate) fn keep_copyright(&self) -> bool {
        self.main()
            .get_bool(keys::KEEP_COPYRIGHT, self.config.keep_copyright)
    }

    pub(crate) fn strip_color_profile(&self) -> bool {
        self.main()
            .get_bool(keys::STRIP_COLOR_PROFILE, self.config.strip_color_profile)
    }

    pub(crate) fn resizing_type(&self) -> ResizeType {
        self.get(keys::RESIZING_TYPE, ResizeType::Fit)
    }

    pub(crate) fn format(&self) -> Type {
        self.main().get(keys::FORMAT, Type::Unknown)
    }

    pub(crate) fn set_format(&self, format: Type) {
        self.set(keys::FORMAT, format);
    }

    pub(crate) fn should_skip_format_processing(&self, in_format: Type) -> bool {
        self.config.skip_processing_formats.contains(&in_format)
            || self
                .main()
                .slice_contains(keys::SKIP_PROCESSING, &in_format)
    }

    pub(crate) fn background(&self) -> Rgb {
        self.get(keys::BACKGROUND, Rgb::WHITE)
    }

    pub(crate) fn padding_enabled(&self) -> bool {
        self.padding_top() != 0
            || self.padding_right() != 0
            || self.padding_bottom() != 0
            || self.padding_left() != 0
    }

    pub(crate) fn disable_trim(&self) {
        self.delete(keys::TRIM_THRESHOLD);
    }

    pub(crate) fn trim_color(&self) -> Rgb {
        self.get(keys::TRIM_COLOR, Rgb::BLACK)
    }

    pub(crate) fn set_watermark_opacity(&self, opacity: f64) {
        self.set(keys::WATERMARK_OPACITY, opacity);
    }

    pub(crate) fn delete_watermark_opacity(&self) {
        self.delete(keys::WATERMARK_OPACITY);
    }

    pub(crate) fn watermark_position(&self) -> GravityType {
        self.get(keys::WATERMARK_POSITION, GravityType::Center)
    }

    /// The first one that is set: the general quality in the options, the
    /// quality of the format in the options, the quality of the format in the
    /// config, the general quality in the config.
    pub(crate) fn quality(&self, format: Type) -> i64 {
        let main = self.main();

        let quality = main.get_int(keys::QUALITY, 0);
        if quality > 0 {
            return quality;
        }

        let quality = main.get_int(&keys::format_quality(format), 0);
        if quality > 0 {
            return quality;
        }

        match self.config.format_quality.get(&format) {
            Some(&quality) if quality > 0 => quality,
            _ => self.config.quality,
        }
    }

    pub(crate) fn max_src_resolution(&self) -> i64 {
        self.security_checker.max_src_resolution(&self.main())
    }

    pub(crate) fn max_animation_frames(&self) -> i64 {
        self.security_checker.max_animation_frames(&self.main())
    }

    pub(crate) fn max_result_dimension(&self) -> i64 {
        self.security_checker.max_result_dimension(&self.main())
    }
}
