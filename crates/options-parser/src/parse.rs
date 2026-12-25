use imgproxy_base::errctx::Result;
use imgproxy_color::Rgb;
use imgproxy_options::{OptionValue, Options, keys};
use imgproxy_processing::{EXTEND_GRAVITY_TYPES, GRAVITY_TYPES, GravityType};
use tracing::warn;

use crate::errors::{new_invalid_args_error, new_invalid_argument_error};
use crate::strconv;
use crate::url::decode_base64;

pub(crate) fn ensure_max_args(name: &str, args: &[String], max_args: usize) -> Result<()> {
    if args.len() > max_args {
        return Err(new_invalid_args_error(name, args));
    }

    Ok(())
}

/// The argument at `i` if it is present and not empty, as a slice for the
/// functions below.
pub(crate) fn non_empty_arg(args: &[String], i: usize) -> Option<&[String]> {
    args.get(i..=i).filter(|arg| !arg[0].is_empty())
}

pub(crate) fn single_arg<'a>(key: &str, args: &'a [String]) -> Result<&'a str> {
    ensure_max_args(key, args, 1)?;
    Ok(&args[0])
}

/// Parses the only argument. The range check is negative because Go accepts a
/// NaN wherever it compares with `f < 0`.
fn parse_checked<T: Copy>(
    key: &str,
    args: &[String],
    parse: fn(&str) -> Option<T>,
    is_out_of_range: impl FnOnce(T) -> bool,
    expected: &str,
) -> Result<T> {
    let arg = single_arg(key, args)?;

    match parse(arg) {
        Some(v) if !is_out_of_range(v) => Ok(v),
        _ => Err(new_invalid_argument_error(key, arg, &[expected])),
    }
}

/// An invalid value is a warning and means `false`.
pub(crate) fn parse_bool(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let arg = single_arg(key, args)?;

    let b = strconv::parse_bool(arg).unwrap_or_else(|| {
        warn!("{key} `{arg}` is not a valid boolean value. Treated as false");
        false
    });

    o.set(key, b);

    Ok(())
}

pub(crate) fn parse_float(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let f = strconv::parse_float(single_arg(key, args)?)
        .ok_or_else(|| new_invalid_args_error(key, args))?;

    o.set(key, f);

    Ok(())
}

pub(crate) fn parse_positive_float(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(
        key,
        args,
        strconv::parse_float,
        |f| f < 0.0,
        "positive number or 0",
    )?;
    o.set(key, v);
    Ok(())
}

pub(crate) fn parse_positive_non_zero_float(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(
        key,
        args,
        strconv::parse_float,
        |f| f <= 0.0,
        "positive number",
    )?;
    o.set(key, v);
    Ok(())
}

#[expect(clippy::manual_range_contains, reason = "a range rejects a NaN")]
pub(crate) fn parse_opacity_float(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(
        key,
        args,
        strconv::parse_float,
        |f| f < 0.0 || f > 1.0,
        "number in range 0-1",
    )?;
    o.set(key, v);
    Ok(())
}

pub(crate) fn parse_int(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(key, args, strconv::parse_int, |_| false, "integer number")?;
    o.set(key, v);
    Ok(())
}

pub(crate) fn parse_positive_int(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(
        key,
        args,
        strconv::parse_int,
        |i| i < 0,
        "positive number or 0",
    )?;
    o.set(key, v);
    Ok(())
}

pub(crate) fn parse_positive_non_zero_int(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(key, args, strconv::parse_int, |i| i <= 0, "positive number")?;
    o.set(key, v);
    Ok(())
}

pub(crate) fn parse_quality_int(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(
        key,
        args,
        strconv::parse_int,
        |i| !(0..=100).contains(&i),
        "number in range 0-100",
    )?;
    o.set(key, v);
    Ok(())
}

/// The argument is in megapixels, the stored value is in pixels.
pub(crate) fn parse_resolution(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let v = parse_checked(
        key,
        args,
        strconv::parse_float,
        |f| f < 0.0,
        "positive number or 0",
    )?;
    o.set(key, (v * 1_000_000.0) as i64);
    Ok(())
}

pub(crate) fn parse_base64_string(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let arg = single_arg(key, args)?;

    let decoded = decode_base64(arg)
        .ok_or_else(|| new_invalid_argument_error(key, arg, &["URL-safe base64-encoded string"]))?;

    o.set(key, String::from_utf8_lossy(&decoded).into_owned());

    Ok(())
}

pub(crate) fn parse_hex_rgb_color(o: &Options, key: &str, args: &[String]) -> Result<()> {
    let arg = single_arg(key, args)?;

    let color = Rgb::from_hex(arg)
        .map_err(|_| new_invalid_argument_error(key, arg, &["hex-encoded color"]))?;

    o.set(key, color);

    Ok(())
}

pub(crate) fn parse_from_map<T: OptionValue + Copy>(
    o: &Options,
    key: &str,
    map: &[(&str, T)],
    args: &[String],
) -> Result<()> {
    let arg = single_arg(key, args)?;

    let Some((_, v)) = map.iter().find(|(name, _)| *name == arg) else {
        let names: Vec<&str> = map.iter().map(|(name, _)| *name).collect();
        return Err(new_invalid_argument_error(key, arg, &names));
    };

    o.set(key, *v);

    Ok(())
}

pub(crate) fn parse_gravity_type(
    o: &Options,
    key: &str,
    allowed_types: &[GravityType],
    args: &[String],
) -> Result<GravityType> {
    let arg = single_arg(key, args)?;

    let gravity = GRAVITY_TYPES
        .iter()
        .find(|(name, _)| *name == arg)
        .map(|(_, gravity)| *gravity)
        .filter(|gravity| allowed_types.contains(gravity))
        .ok_or_else(|| {
            let names: Vec<&str> = allowed_types.iter().map(|t| t.as_str()).collect();
            new_invalid_argument_error(key, arg, &names)
        })?;

    o.set(key, gravity);

    Ok(gravity)
}

pub(crate) fn parse_gravity(
    o: &Options,
    key: &str,
    allowed_types: &[GravityType],
    args: &[String],
) -> Result<()> {
    let key_type = format!("{key}{}", keys::SUFFIX_TYPE);
    let key_x_offset = format!("{key}{}", keys::SUFFIX_X_OFFSET);
    let key_y_offset = format!("{key}{}", keys::SUFFIX_Y_OFFSET);

    let gravity = parse_gravity_type(o, &key_type, allowed_types, &args[..1])?;

    let is_args_number_valid = match gravity {
        GravityType::Smart => args.len() == 1,
        GravityType::FocusPoint => args.len() == 3,
        _ => args.len() <= 3,
    };
    if !is_args_number_valid {
        return Err(new_invalid_args_error(key, args));
    }

    if gravity == GravityType::Smart {
        o.delete(&key_x_offset);
        o.delete(&key_y_offset);
        return Ok(());
    }

    for (i, key) in [(1, key_x_offset), (2, key_y_offset)] {
        let Some([arg]) = non_empty_arg(args, i) else {
            continue;
        };

        let offset = strconv::parse_float(arg)
            .filter(|v| gravity != GravityType::FocusPoint || (0.0..=1.0).contains(v))
            .ok_or_else(|| new_invalid_argument_error(&key, arg, &[]))?;

        o.set(&key, offset);
    }

    Ok(())
}

pub(crate) fn parse_extend(o: &Options, key: &str, args: &[String]) -> Result<()> {
    ensure_max_args(key, args, 4)?;

    parse_bool(o, &format!("{key}{}", keys::SUFFIX_ENABLED), &args[..1])?;

    if args.len() > 1 {
        let key = format!("{key}{}", keys::SUFFIX_GRAVITY);
        parse_gravity(o, &key, EXTEND_GRAVITY_TYPES, &args[1..])?;
    }

    Ok(())
}
