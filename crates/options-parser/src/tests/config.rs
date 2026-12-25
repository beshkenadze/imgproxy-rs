use std::io::Write;

use imgproxy_env::Env;
use tempfile::NamedTempFile;

use crate::Config;

fn presets_file(content: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(content.as_bytes()).unwrap();
    file
}

fn load(pairs: &[(&str, &str)]) -> imgproxy_base::errctx::Result<Config> {
    Config::load_from_env(&Env::from_pairs(pairs.iter().copied()))
}

#[test]
fn presets_present() {
    let c = load(&[
        ("IMGPROXY_PRESETS_SEPARATOR", ","),
        ("IMGPROXY_PRESETS", "preset1,preset2,preset3"),
    ])
    .unwrap();

    assert_eq!(c.presets, ["preset1", "preset2", "preset3"]);
}

#[test]
fn presets_empty() {
    let c = load(&[
        ("IMGPROXY_PRESETS_SEPARATOR", ","),
        ("IMGPROXY_PRESETS", ""),
    ])
    .unwrap();

    assert!(c.presets.is_empty());
}

#[test]
fn presets_from_file() {
    let file = presets_file("file_preset1\nfile_preset2\n");
    let path = file.path().to_str().unwrap();
    let c = load(&[("IMGPROXY_PRESETS_PATH", path), ("IMGPROXY_PRESETS", "")]).unwrap();

    assert_eq!(c.presets, ["file_preset1", "file_preset2"]);
}

#[test]
fn presets_file_empty() {
    let file = presets_file("");
    let path = file.path().to_str().unwrap();
    let c = load(&[("IMGPROXY_PRESETS_PATH", path), ("IMGPROXY_PRESETS", "")]).unwrap();

    assert!(c.presets.is_empty());
}

#[test]
fn presets_file_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("non-existent-presets-file.txt");

    assert!(load(&[("IMGPROXY_PRESETS_PATH", path.to_str().unwrap())]).is_err());
}

#[test]
fn presets_from_both_sources() {
    let file = presets_file("file_preset1\nfile_preset2\n");
    let c = load(&[
        ("IMGPROXY_PRESETS_SEPARATOR", ","),
        ("IMGPROXY_PRESETS", "preset1,preset2"),
        ("IMGPROXY_PRESETS_PATH", file.path().to_str().unwrap()),
    ])
    .unwrap();

    assert_eq!(
        c.presets,
        ["preset1", "preset2", "file_preset1", "file_preset2"]
    );
}

#[test]
fn all_variables_are_loaded() {
    let c = load(&[
        ("IMGPROXY_ONLY_PRESETS", "true"),
        ("IMGPROXY_ALLOWED_PROCESSING_OPTIONS", "w, h"),
        ("IMGPROXY_ALLOW_SECURITY_OPTIONS", "1"),
        ("IMGPROXY_ARGUMENTS_SEPARATOR", ","),
        ("IMGPROXY_BASE_URL", "http://images.dev/"),
        ("IMGPROXY_URL_REPLACEMENTS", "mys3://=s3://bucket/"),
        ("IMGPROXY_BASE64_URL_INCLUDES_FILENAME", "true"),
    ])
    .unwrap();

    assert!(c.only_presets);
    assert_eq!(c.allowed_processing_options, ["w", "h"]);
    assert!(c.allow_security_options);
    assert_eq!(c.arguments_separator, ",");
    assert_eq!(c.base_url, "http://images.dev/");
    assert_eq!(c.url_replacements[0].regexp.as_str(), "^mys3://");
    assert_eq!(c.url_replacements[0].replacement, "s3://bucket/");
    assert!(c.base64_url_includes_filename);
}

#[test]
fn empty_arguments_separator_is_invalid() {
    let c = Config {
        arguments_separator: String::new(),
        ..Config::default()
    };

    let err = c.validate(&Env::default()).unwrap_err().to_string();
    assert!(err.contains("IMGPROXY_ARGUMENTS_SEPARATOR") && err.contains("cannot be empty"));
}
