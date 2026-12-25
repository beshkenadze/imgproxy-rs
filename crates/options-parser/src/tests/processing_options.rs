use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_clientfeatures::Features;
use imgproxy_color::Rgb;
use imgproxy_imagetype::Type;
use imgproxy_options::{Options, keys};
use imgproxy_processing::{GravityType, ResizeType};
use regex::Regex;

use crate::{Config, UrlReplacement};

const PLAIN_URL: &str = "plain/http://images.dev/lorem/ipsum.jpg";
const ORIGIN_URL: &str = "http://images.dev/lorem/ipsum.jpg?param=value";

fn parse_with(config: Config, path: &str) -> Result<(Options, String)> {
    super::new_parser(config).unwrap().parse_path(path, None)
}

/// Parses a path that has the given options and a plain source URL.
fn parse_options(options: &str) -> Options {
    let path = format!("/{options}/{PLAIN_URL}");
    parse_with(Config::default(), &path).unwrap().0
}

fn parse_error(options: &str) -> Error {
    let path = format!("/{options}/{PLAIN_URL}");
    parse_with(Config::default(), &path).unwrap_err()
}

fn with_presets(presets: &[&str]) -> Config {
    Config {
        presets: presets.iter().map(|preset| (*preset).to_owned()).collect(),
        ..Config::default()
    }
}

fn with_base_url() -> Config {
    Config {
        base_url: "http://images.dev/".to_owned(),
        ..Config::default()
    }
}

fn with_replacements() -> Config {
    let replacement = |regexp: &str, replacement: &str| UrlReplacement {
        regexp: Regex::new(regexp).unwrap(),
        replacement: replacement.to_owned(),
    };

    Config {
        url_replacements: vec![
            replacement("^test://([^/]*)/", "test2://images.dev/${1}/dolor/"),
            replacement("^test2://", "http://"),
        ],
        ..Config::default()
    }
}

fn base64_url(url: &str) -> String {
    URL_SAFE_NO_PAD.encode(url)
}

/// Escapes everything that Go `url.PathEscape` escapes in the test URLs.
fn path_escape(url: &str) -> String {
    url.replace('/', "%2F").replace('?', "%3F")
}

fn format_of(o: &Options) -> Type {
    o.get(keys::FORMAT, Type::Unknown)
}

fn resizing_type(o: &Options) -> ResizeType {
    o.get(keys::RESIZING_TYPE, ResizeType::Fit)
}

fn gravity(o: &Options, key: &str) -> GravityType {
    o.get(key, GravityType::Unknown)
}

fn used_presets(o: &Options) -> Vec<String> {
    o.get(keys::USED_PRESETS, Vec::new())
}

#[test]
fn parse_urls() {
    let with_filename = || Config {
        base64_url_includes_filename: true,
        ..Config::default()
    };
    let base64 = base64_url(ORIGIN_URL);
    let escaped = path_escape(ORIGIN_URL);
    let plain = "http://images.dev/lorem/ipsum.jpg";
    let replaced = "http://images.dev/lorem/dolor/ipsum.jpg";

    for (name, config, path, url, format) in [
        (
            "base64",
            Config::default(),
            format!("{base64}.png"),
            ORIGIN_URL,
            Type::Png,
        ),
        (
            "base64 with filename",
            with_filename(),
            format!("{base64}.png/puppy.jpg"),
            ORIGIN_URL,
            Type::Png,
        ),
        (
            "base64 without extension",
            Config::default(),
            base64.clone(),
            ORIGIN_URL,
            Type::Unknown,
        ),
        (
            "base64 with base",
            with_base_url(),
            format!("{}.png", base64_url("lorem/ipsum.jpg?param=value")),
            ORIGIN_URL,
            Type::Png,
        ),
        (
            "base64 with replacement",
            with_replacements(),
            format!("{}.png", base64_url("test://lorem/ipsum.jpg?param=value")),
            "http://images.dev/lorem/dolor/ipsum.jpg?param=value",
            Type::Png,
        ),
        (
            "plain",
            Config::default(),
            format!("plain/{plain}@png"),
            plain,
            Type::Png,
        ),
        (
            "plain without extension",
            Config::default(),
            format!("plain/{plain}"),
            plain,
            Type::Unknown,
        ),
        (
            "plain escaped",
            Config::default(),
            format!("plain/{escaped}@png"),
            ORIGIN_URL,
            Type::Png,
        ),
        (
            "plain with base",
            with_base_url(),
            "plain/lorem/ipsum.jpg@png".to_owned(),
            plain,
            Type::Png,
        ),
        (
            "plain with replacement",
            with_replacements(),
            "plain/test://lorem/ipsum.jpg@png".to_owned(),
            replaced,
            Type::Png,
        ),
        (
            "plain escaped with base",
            with_base_url(),
            format!("plain/{}@png", path_escape("lorem/ipsum.jpg?param=value")),
            ORIGIN_URL,
            Type::Png,
        ),
    ] {
        let (o, image_url) = parse_with(config, &format!("/size:100:100/{path}")).unwrap();

        assert_eq!(image_url, url, "{name}");
        assert_eq!(format_of(&o), format, "{name}");
    }
}

#[test]
fn parse_with_arguments_separator() {
    let config = Config {
        arguments_separator: ",".to_owned(),
        ..Config::default()
    };
    let (o, _) = parse_with(config, &format!("/size,100,100,1/{PLAIN_URL}")).unwrap();

    assert_eq!(o.get_int(keys::WIDTH, 0), 100);
    assert_eq!(o.get_int(keys::HEIGHT, 0), 100);
    assert!(o.get_bool(keys::ENLARGE, false));
}

#[test]
fn parse_path_format() {
    assert_eq!(format_of(&parse_options("format:webp")), Type::Webp);
}

#[test]
fn parse_path_resize() {
    let o = parse_options("resize:fill:100:200:1");

    assert_eq!(resizing_type(&o), ResizeType::Fill);
    assert_eq!(o.get_int(keys::WIDTH, 0), 100);
    assert_eq!(o.get_int(keys::HEIGHT, 0), 200);
    assert!(o.get_bool(keys::ENLARGE, false));
}

#[test]
fn parse_path_resizing_type() {
    let o = parse_options("resizing_type:fill");

    assert_eq!(resizing_type(&o), ResizeType::Fill);
}

#[test]
fn parse_path_size() {
    let o = parse_options("size:100:200:1");

    assert_eq!(o.get_int(keys::WIDTH, 0), 100);
    assert_eq!(o.get_int(keys::HEIGHT, 0), 200);
    assert!(o.get_bool(keys::ENLARGE, false));
}

#[test]
fn parse_path_width() {
    assert_eq!(parse_options("width:100").get_int(keys::WIDTH, 0), 100);
}

#[test]
fn parse_path_height() {
    assert_eq!(parse_options("height:100").get_int(keys::HEIGHT, 0), 100);
}

#[test]
fn parse_path_enlarge() {
    assert!(parse_options("enlarge:1").get_bool(keys::ENLARGE, false));
}

#[test]
fn parse_path_extend() {
    let o = parse_options("extend:1:so:10:20");

    assert!(o.get_bool(keys::EXTEND_ENABLED, false));
    assert_eq!(gravity(&o, keys::EXTEND_GRAVITY_TYPE), GravityType::South);
    assert_eq!(o.get_float(keys::EXTEND_GRAVITY_X_OFFSET, 0.0), 10.0);
    assert_eq!(o.get_float(keys::EXTEND_GRAVITY_Y_OFFSET, 0.0), 20.0);
}

#[test]
fn parse_path_extend_smart_gravity() {
    parse_error("extend:1:sm");
}

#[test]
fn parse_path_extend_replicate_gravity() {
    parse_error("extend:1:re");
}

#[test]
fn parse_path_gravity() {
    let o = parse_options("gravity:soea");

    assert_eq!(gravity(&o, keys::GRAVITY_TYPE), GravityType::SouthEast);
}

#[test]
fn parse_path_gravity_focus_point() {
    let o = parse_options("gravity:fp:0.5:0.75");

    assert_eq!(gravity(&o, keys::GRAVITY_TYPE), GravityType::FocusPoint);
    assert_eq!(o.get_float(keys::GRAVITY_X_OFFSET, 0.0), 0.5);
    assert_eq!(o.get_float(keys::GRAVITY_Y_OFFSET, 0.0), 0.75);
}

#[test]
fn parse_path_gravity_replicate() {
    parse_error("gravity:re");
}

#[test]
fn parse_path_crop() {
    let o = parse_options("crop:100:200");

    assert_eq!(o.get_float(keys::CROP_WIDTH, 0.0), 100.0);
    assert_eq!(o.get_float(keys::CROP_HEIGHT, 0.0), 200.0);
    assert_eq!(gravity(&o, keys::CROP_GRAVITY_TYPE), GravityType::Unknown);
    assert_eq!(o.get_float(keys::CROP_GRAVITY_X_OFFSET, 0.0), 0.0);
    assert_eq!(o.get_float(keys::CROP_GRAVITY_Y_OFFSET, 0.0), 0.0);
}

#[test]
fn parse_path_crop_gravity() {
    let o = parse_options("crop:100:200:nowe:10:20");

    assert_eq!(o.get_float(keys::CROP_WIDTH, 0.0), 100.0);
    assert_eq!(o.get_float(keys::CROP_HEIGHT, 0.0), 200.0);
    assert_eq!(gravity(&o, keys::CROP_GRAVITY_TYPE), GravityType::NorthWest);
    assert_eq!(o.get_float(keys::CROP_GRAVITY_X_OFFSET, 0.0), 10.0);
    assert_eq!(o.get_float(keys::CROP_GRAVITY_Y_OFFSET, 0.0), 20.0);
}

#[test]
fn parse_path_crop_gravity_replicate() {
    parse_error("crop:100:200:re");
}

#[test]
fn parse_path_quality() {
    assert_eq!(parse_options("quality:55").get_int(keys::QUALITY, 0), 55);
}

#[test]
fn parse_path_background() {
    let o = parse_options("background:128:129:130");

    assert_eq!(o.get(keys::BACKGROUND, Rgb::BLACK), Rgb::new(128, 129, 130));
}

#[test]
fn parse_path_background_hex() {
    let o = parse_options("background:ffddee");

    assert_eq!(
        o.get(keys::BACKGROUND, Rgb::BLACK),
        Rgb::new(0xff, 0xdd, 0xee)
    );
}

#[test]
fn parse_path_background_disable() {
    let o = parse_options("background:fff/background:");

    assert!(!o.has(keys::BACKGROUND));
}

#[test]
fn parse_path_blur() {
    assert_eq!(parse_options("blur:0.2").get_float(keys::BLUR, 0.0), 0.2);
}

#[test]
fn parse_path_sharpen() {
    let o = parse_options("sharpen:0.2");

    assert_eq!(o.get_float(keys::SHARPEN, 0.0), 0.2);
}

#[test]
fn parse_path_dpr() {
    assert_eq!(parse_options("dpr:2").get_float(keys::DPR, 1.0), 2.0);
}

#[test]
fn parse_path_watermark() {
    let o = parse_options("watermark:0.5:soea:10:20:0.6");

    assert_eq!(o.get_float(keys::WATERMARK_OPACITY, 0.0), 0.5);
    assert_eq!(
        gravity(&o, keys::WATERMARK_POSITION),
        GravityType::SouthEast
    );
    assert_eq!(o.get_float(keys::WATERMARK_X_OFFSET, 0.0), 10.0);
    assert_eq!(o.get_float(keys::WATERMARK_Y_OFFSET, 0.0), 20.0);
    assert_eq!(o.get_float(keys::WATERMARK_SCALE, 0.0), 0.6);
}

#[test]
fn parse_path_watermark_zero_scale() {
    let o = parse_options("watermark:1:ce:0:0:0");

    assert_eq!(o.get_float(keys::WATERMARK_SCALE, -1.0), 0.0);
}

#[test]
fn parse_path_watermark_negative_scale() {
    parse_error("watermark:1:ce:0:0:-1");
}

#[test]
fn parse_path_preset() {
    let config = with_presets(&["test1=resizing_type:fill", "test2=blur:0.2/quality:50"]);
    let (o, _) = parse_with(config, &format!("/preset:test1:test2/{PLAIN_URL}")).unwrap();

    assert_eq!(resizing_type(&o), ResizeType::Fill);
    assert_eq!(o.get_float(keys::BLUR, 0.0), 0.2);
    assert_eq!(o.get_int(keys::QUALITY, 0), 50);
    assert_eq!(used_presets(&o), ["test1", "test2"]);
}

#[test]
fn parse_path_preset_default() {
    let config = with_presets(&["default=resizing_type:fill/blur:0.2/quality:50"]);
    let (o, _) = parse_with(config, &format!("/quality:70/{PLAIN_URL}")).unwrap();

    assert_eq!(resizing_type(&o), ResizeType::Fill);
    assert_eq!(o.get_float(keys::BLUR, 0.0), 0.2);
    assert_eq!(o.get_int(keys::QUALITY, 0), 70);
    assert_eq!(used_presets(&o), ["default"]);
}

#[test]
fn parse_path_preset_loop_detection() {
    let config = with_presets(&[
        "test1=resizing_type:fill/preset:test2",
        "test2=blur:0.2/preset:test1",
    ]);
    let (o, _) = parse_with(config, &format!("/preset:test1/{PLAIN_URL}")).unwrap();

    assert_eq!(used_presets(&o), ["test1", "test2"]);
}

#[test]
fn parse_path_cachebuster() {
    let o = parse_options("cachebuster:123");

    assert_eq!(o.get_string(keys::CACHE_BUSTER, ""), "123");
}

#[test]
fn parse_path_strip_metadata() {
    assert!(parse_options("strip_metadata:true").get_bool(keys::STRIP_METADATA, false));
}

#[test]
fn parse_path_preserve_hdr() {
    assert!(parse_options("ph:1").get_bool(keys::PRESERVE_HDR, false));
}

/// Checks which of the format flags the features set.
fn assert_format_flags(extension: &str, features: Features, expected: &[&str]) {
    let path = format!("/{PLAIN_URL}{extension}");
    let (o, _) = super::new_parser(Config::default())
        .unwrap()
        .parse_path(&path, Some(&features))
        .unwrap();

    for key in [
        keys::PREFER_WEBP,
        keys::ENFORCE_WEBP,
        keys::PREFER_AVIF,
        keys::ENFORCE_AVIF,
        keys::PREFER_JXL,
        keys::ENFORCE_JXL,
    ] {
        assert_eq!(o.get_bool(key, false), expected.contains(&key), "{key}");
    }
}

#[test]
fn parse_path_webp_detection() {
    let features = Features {
        prefer_webp: true,
        ..Features::default()
    };
    assert_format_flags("", features, &[keys::PREFER_WEBP]);
}

#[test]
fn parse_path_webp_enforce() {
    let features = Features {
        enforce_webp: true,
        ..Features::default()
    };
    assert_format_flags("@png", features, &[keys::PREFER_WEBP, keys::ENFORCE_WEBP]);
}

#[test]
fn parse_path_avif_detection() {
    let features = Features {
        prefer_avif: true,
        ..Features::default()
    };
    assert_format_flags("", features, &[keys::PREFER_AVIF]);
}

#[test]
fn parse_path_avif_enforce() {
    let features = Features {
        enforce_avif: true,
        ..Features::default()
    };
    assert_format_flags("@png", features, &[keys::PREFER_AVIF, keys::ENFORCE_AVIF]);
}

#[test]
fn parse_path_jxl_detection() {
    let features = Features {
        prefer_jxl: true,
        ..Features::default()
    };
    assert_format_flags("", features, &[keys::PREFER_JXL]);
}

#[test]
fn parse_path_jxl_enforce() {
    let features = Features {
        enforce_jxl: true,
        ..Features::default()
    };
    assert_format_flags("@png", features, &[keys::PREFER_JXL, keys::ENFORCE_JXL]);
}

fn parse_with_client_hints(path: &str, width: i64, dpr: f64) -> (i64, f64) {
    let features = Features {
        client_hints_width: width,
        client_hints_dpr: dpr,
        ..Features::default()
    };
    let (o, _) = super::new_parser(Config::default())
        .unwrap()
        .parse_path(path, Some(&features))
        .unwrap();

    (o.get_int(keys::WIDTH, 0), o.get_float(keys::DPR, 1.0))
}

#[test]
fn parse_path_client_hints() {
    let path = format!("/{PLAIN_URL}@png");

    for (name, width, dpr, expected) in [
        ("no client hints", 0, 0.0, (0, 1.0)),
        ("width only", 100, 0.0, (100, 1.0)),
        ("dpr only", 0, 2.0, (0, 2.0)),
        ("width and dpr", 100, 2.0, (50, 2.0)),
    ] {
        assert_eq!(
            parse_with_client_hints(&path, width, dpr),
            expected,
            "{name}"
        );
    }
}

#[test]
fn parse_path_client_hints_redefine() {
    let path = format!("/width:150/dpr:3.0/{PLAIN_URL}@png");

    assert_eq!(parse_with_client_hints(&path, 100, 2.0), (150, 3.0));
}

#[test]
fn parse_skip_processing() {
    let o = parse_options("skp:jpg:png");

    assert_eq!(
        o.get(keys::SKIP_PROCESSING, Vec::<Type>::new()),
        [Type::Jpeg, Type::Png]
    );
}

#[test]
fn parse_skip_processing_invalid() {
    assert_eq!(
        parse_error("skp:jpg:png:bad_format").to_string(),
        "Invalid image format in skip_processing: bad_format"
    );
}

#[test]
fn parse_expires() {
    let o = parse_options("exp:32503669200");

    assert_eq!(
        o.get_time(keys::EXPIRES),
        Some(UNIX_EPOCH + Duration::from_secs(32_503_669_200))
    );
}

#[test]
fn parse_expires_expired() {
    assert_eq!(parse_error("exp:1609448400").to_string(), "Expired URL");
}

#[test]
fn parse_path_only_presets() {
    for (path, url) in [
        (format!("{PLAIN_URL}@png"), &PLAIN_URL["plain/".len()..]),
        (format!("{}.png", base64_url(ORIGIN_URL)), ORIGIN_URL),
    ] {
        let config = Config {
            only_presets: true,
            ..with_presets(&["test1=blur:0.2", "test2=quality:50"])
        };
        let (o, image_url) = parse_with(config, &format!("/test1:test2/{path}")).unwrap();

        assert_eq!(o.get_float(keys::BLUR, 0.0), 0.2);
        assert_eq!(o.get_int(keys::QUALITY, 0), 50);
        assert_eq!(format_of(&o), Type::Png);
        assert_eq!(image_url, url);
    }
}

#[test]
fn parse_allowed_options() {
    let forbidden = Some("Forbidden processing option blur");

    for (options, expected_error) in [
        ("w:100/h:200", None),
        ("w:100/h:200/blur:10", forbidden),
        ("w:100/h:200/pr:test1", None),
        ("w:100/h:200/pr:test1/blur:10", forbidden),
    ] {
        let config = Config {
            allowed_processing_options: ["w", "h", "pr"].map(str::to_owned).to_vec(),
            ..with_presets(&["test1=blur:0.2"])
        };
        let path = format!("/{options}/{}.png", base64_url(ORIGIN_URL));
        let err = parse_with(config, &path).err().map(|err| err.to_string());

        assert_eq!(err.as_deref(), expected_error, "{options}");
    }
}

/// Go compares with `f < 0`, which is false for a NaN.
#[test]
fn nan_passes_all_checks_but_the_focus_point_one() {
    let o = parse_options("wm:NaN:ce:nan/dpr:NaN/blur:nan/g:ce:NaN");

    for key in [
        keys::WATERMARK_OPACITY,
        keys::WATERMARK_X_OFFSET,
        keys::DPR,
        keys::BLUR,
        keys::GRAVITY_X_OFFSET,
    ] {
        assert!(o.get_float(key, 0.0).is_nan(), "{key}");
    }

    assert_eq!(
        parse_error("g:fp:NaN:0").to_string(),
        "Invalid gravity.x_offset: NaN"
    );
}

#[test]
fn bytes_that_are_not_utf8() {
    let (_, url) = parse_with(Config::default(), "/plain/http://images.dev/%ff%C3%A9").unwrap();
    assert_eq!(url, "http://images.dev/%FFé");

    let o = parse_options("fn:_2E:1");
    assert_eq!(o.get_string(keys::FILENAME, ""), "\u{fffd}a");
}
