use std::slice;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use imgproxy_base::errctx::Result;
use imgproxy_color::Rgb;
use imgproxy_imagetype::Type;
use imgproxy_options::{Options, keys};
use imgproxy_processing::{CROP_GRAVITY_TYPES, RESIZE_TYPES, WATERMARK_GRAVITY_TYPES};
use tracing::warn;

use crate::Parser;
use crate::errors::{
    new_invalid_args_error, new_invalid_argument_error, new_option_argument_error,
};
use crate::parse::*;
use crate::strconv;

pub(crate) fn apply_size_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("size", args, 7)?;

    if let Some(arg) = non_empty_arg(args, 0) {
        parse_positive_int(o, keys::WIDTH, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 1) {
        parse_positive_int(o, keys::HEIGHT, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 2) {
        parse_bool(o, keys::ENLARGE, arg)?;
    }

    if non_empty_arg(args, 3).is_some() {
        parse_extend(o, keys::PREFIX_EXTEND, &args[3..])?;
    }

    Ok(())
}

pub(crate) fn apply_resizing_type_option(o: &Options, args: &[String]) -> Result<()> {
    parse_from_map(o, keys::RESIZING_TYPE, RESIZE_TYPES, args)
}

pub(crate) fn apply_resize_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("resize", args, 8)?;

    if let Some(arg) = non_empty_arg(args, 0) {
        apply_resizing_type_option(o, arg)?;
    }

    if args.len() > 1 {
        apply_size_option(o, &args[1..])?;
    }

    Ok(())
}

pub(crate) fn apply_zoom_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("zoom", args, 2)?;

    parse_positive_non_zero_float(o, keys::ZOOM_WIDTH, &args[..1])?;

    if args.len() < 2 {
        o.copy_value(keys::ZOOM_WIDTH, keys::ZOOM_HEIGHT);
        return Ok(());
    }

    parse_positive_non_zero_float(o, keys::ZOOM_HEIGHT, &args[1..])
}

pub(crate) fn apply_gravity_option(o: &Options, args: &[String]) -> Result<()> {
    parse_gravity(o, keys::GRAVITY, CROP_GRAVITY_TYPES, args)
}

pub(crate) fn apply_crop_option(o: &Options, args: &[String]) -> Result<()> {
    parse_positive_float(o, keys::CROP_WIDTH, &args[..1])?;

    if args.len() > 1 {
        parse_positive_float(o, keys::CROP_HEIGHT, &args[1..2])?;
    }

    if args.len() > 2 {
        parse_gravity(o, keys::CROP_GRAVITY, CROP_GRAVITY_TYPES, &args[2..])?;
    }

    Ok(())
}

pub(crate) fn apply_padding_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("padding", args, 4)?;

    if let Some(arg) = non_empty_arg(args, 0) {
        parse_positive_int(o, keys::PADDING_TOP, arg)?;
    }

    for (i, key, fallback) in [
        (1, keys::PADDING_RIGHT, keys::PADDING_TOP),
        (2, keys::PADDING_BOTTOM, keys::PADDING_TOP),
        (3, keys::PADDING_LEFT, keys::PADDING_RIGHT),
    ] {
        match non_empty_arg(args, i) {
            Some(arg) => parse_positive_int(o, key, arg)?,
            None => o.copy_value(fallback, key),
        }
    }

    Ok(())
}

pub(crate) fn apply_trim_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("trim", args, 4)?;

    match non_empty_arg(args, 0) {
        Some(arg) => parse_float(o, keys::TRIM_THRESHOLD, arg)?,
        None => o.delete(keys::TRIM_THRESHOLD),
    }

    match non_empty_arg(args, 1) {
        Some(arg) => parse_hex_rgb_color(o, keys::TRIM_COLOR, arg)?,
        None => o.delete(keys::TRIM_COLOR),
    }

    if let Some(arg) = non_empty_arg(args, 2) {
        parse_bool(o, keys::TRIM_EQUAL_HOR, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 3) {
        parse_bool(o, keys::TRIM_EQUAL_VER, arg)?;
    }

    Ok(())
}

pub(crate) fn apply_rotate_option(o: &Options, args: &[String]) -> Result<()> {
    parse_int(o, keys::ROTATE, args)?;

    if o.get_int(keys::ROTATE, 0) % 90 != 0 {
        let msg = "Rotation angle must be a multiple of 90";
        return Err(new_option_argument_error(keys::ROTATE, msg));
    }

    Ok(())
}

pub(crate) fn apply_flip_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("flip", args, 2)?;

    if let Some(arg) = non_empty_arg(args, 0) {
        parse_bool(o, keys::FLIP_HORIZONTAL, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 1) {
        parse_bool(o, keys::FLIP_VERTICAL, arg)?;
    }

    Ok(())
}

pub(crate) fn apply_format_quality_option(o: &Options, args: &[String]) -> Result<()> {
    const KEY: &str = keys::PREFIX_FORMAT_QUALITY;

    let (pairs, rest) = args.as_chunks::<2>();

    if let [format] = rest {
        let msg = format!("Missing {KEY} for: {format}");
        return Err(new_option_argument_error(KEY, msg));
    }

    for [format, quality] in pairs {
        let f = Type::from_name(format).ok_or_else(|| {
            new_option_argument_error(KEY, format!("Invalid image format: {format}"))
        })?;

        parse_quality_int(o, &keys::format_quality(f), slice::from_ref(quality))?;
    }

    Ok(())
}

pub(crate) fn apply_background_option(o: &Options, args: &[String]) -> Result<()> {
    const KEY: &str = keys::BACKGROUND;

    let channel = |name: &str, arg: &str| {
        strconv::parse_uint8(arg).ok_or_else(|| {
            new_invalid_argument_error(&format!("{KEY}.{name}"), arg, &["number in range 0-255"])
        })
    };

    match args {
        [color] if color.is_empty() => o.delete(KEY),
        [_] => parse_hex_rgb_color(o, KEY, args)?,
        [r, g, b] => {
            let color = Rgb::new(channel("R", r)?, channel("G", g)?, channel("B", b)?);
            o.set(KEY, color);
        }
        _ => return Err(new_invalid_args_error(KEY, args)),
    }

    Ok(())
}

pub(crate) fn apply_watermark_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args("watermark", args, 7)?;

    parse_opacity_float(o, keys::WATERMARK_OPACITY, &args[..1])?;

    if let Some(arg) = non_empty_arg(args, 1) {
        parse_gravity_type(o, keys::WATERMARK_POSITION, WATERMARK_GRAVITY_TYPES, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 2) {
        parse_float(o, keys::WATERMARK_X_OFFSET, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 3) {
        parse_float(o, keys::WATERMARK_Y_OFFSET, arg)?;
    }

    if let Some(arg) = non_empty_arg(args, 4) {
        parse_positive_float(o, keys::WATERMARK_SCALE, arg)?;
    }

    Ok(())
}

pub(crate) fn apply_format_option(o: &Options, args: &[String]) -> Result<()> {
    let arg = single_arg(keys::FORMAT, args)?;

    let f = Type::from_name(arg).ok_or_else(|| {
        new_invalid_argument_error(keys::FORMAT, arg, &["supported image format"])
    })?;

    o.set(keys::FORMAT, f);

    Ok(())
}

pub(crate) fn apply_cache_buster_option(o: &Options, args: &[String]) -> Result<()> {
    let arg = single_arg(keys::CACHE_BUSTER, args)?;

    if arg.is_empty() {
        o.delete(keys::CACHE_BUSTER);
    } else {
        o.set(keys::CACHE_BUSTER, arg.to_owned());
    }

    Ok(())
}

pub(crate) fn apply_skip_processing_formats_option(o: &Options, args: &[String]) -> Result<()> {
    const KEY: &str = keys::SKIP_PROCESSING;

    for format in args {
        let f = Type::from_name(format).ok_or_else(|| {
            new_option_argument_error(KEY, format!("Invalid image format in {KEY}: {format}"))
        })?;

        o.append_to_slice(KEY, [f]);
    }

    Ok(())
}

pub(crate) fn apply_filename_option(o: &Options, args: &[String]) -> Result<()> {
    ensure_max_args(keys::FILENAME, args, 2)?;

    let encoded = args.get(1).and_then(|arg| strconv::parse_bool(arg));

    if encoded == Some(true) {
        return parse_base64_string(o, keys::FILENAME, &args[..1]);
    }

    o.set(keys::FILENAME, args[0].clone());

    Ok(())
}

pub(crate) fn apply_expires_option(o: &Options, args: &[String]) -> Result<()> {
    let arg = single_arg(keys::EXPIRES, args)?;

    // A `SystemTime` holds every `i64` number of seconds on Unix; `None` is for
    // the platforms where it does not.
    let expires = strconv::parse_int(arg).and_then(|timestamp| {
        let offset = Duration::from_secs(timestamp.unsigned_abs());
        if timestamp < 0 {
            UNIX_EPOCH.checked_sub(offset)
        } else {
            UNIX_EPOCH.checked_add(offset)
        }
    });

    let expires = expires
        .ok_or_else(|| new_invalid_argument_error(keys::EXPIRES, arg, &["unix timestamp"]))?;

    // Go compares whole seconds.
    let is_past = SystemTime::now()
        .duration_since(expires)
        .is_ok_and(|age| age >= Duration::from_secs(1));

    if expires > UNIX_EPOCH && is_past {
        return Err(new_option_argument_error(keys::EXPIRES, "Expired URL"));
    }

    o.set(keys::EXPIRES, expires);

    Ok(())
}

impl Parser {
    pub(crate) fn apply_max_src_resolution_option(
        &self,
        o: &Options,
        args: &[String],
    ) -> Result<()> {
        self.is_security_options_allowed()?;
        parse_resolution(o, keys::MAX_SRC_RESOLUTION, args)
    }

    pub(crate) fn apply_max_src_file_size_option(
        &self,
        o: &Options,
        args: &[String],
    ) -> Result<()> {
        self.is_security_options_allowed()?;
        parse_int(o, keys::MAX_SRC_FILE_SIZE, args)
    }

    pub(crate) fn apply_max_animation_frames_option(
        &self,
        o: &Options,
        args: &[String],
    ) -> Result<()> {
        self.is_security_options_allowed()?;
        parse_positive_non_zero_int(o, keys::MAX_ANIMATION_FRAMES, args)
    }

    pub(crate) fn apply_max_animation_frame_resolution_option(
        &self,
        o: &Options,
        args: &[String],
    ) -> Result<()> {
        self.is_security_options_allowed()?;
        parse_resolution(o, keys::MAX_ANIMATION_FRAME_RESOLUTION, args)
    }

    pub(crate) fn apply_max_result_dimension_option(
        &self,
        o: &Options,
        args: &[String],
    ) -> Result<()> {
        self.is_security_options_allowed()?;
        parse_int(o, keys::MAX_RESULT_DIMENSION, args)
    }

    /// `used_presets` are the presets that are being applied right now, from
    /// the outermost to the innermost.
    pub(crate) fn apply_preset_option(
        &self,
        o: &Options,
        args: &[String],
        used_presets: &[&str],
    ) -> Result<()> {
        for preset in args {
            let opts = self.presets.get(preset).ok_or_else(|| {
                new_option_argument_error("preset", format!("Unknown preset: {preset}"))
            })?;

            if used_presets.contains(&preset.as_str()) {
                warn!("Recursive preset usage is detected: {preset}");
                continue;
            }

            o.append_to_slice(keys::USED_PRESETS, [preset.clone()]);

            let used_presets = [used_presets, &[preset.as_str()]].concat();
            self.apply_url_options(o, opts, true, &used_presets)?;
        }

        Ok(())
    }
}
