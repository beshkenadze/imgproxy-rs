use imgproxy_base::errctx::Result;

use crate::url_options::UrlOption;
use crate::{Config, Parser};

fn new_parser(preset: &str) -> Result<Parser> {
    super::new_parser(Config {
        presets: vec![preset.to_owned()],
        ..Config::default()
    })
}

fn error(preset: &str) -> String {
    new_parser(preset).unwrap_err().to_string()
}

fn url_option(name: &str, args: &[&str]) -> UrlOption {
    UrlOption {
        name: name.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
    }
}

#[test]
fn parse_preset() {
    let p = new_parser("test=resize:fit:100:200/sharpen:2").unwrap();

    assert_eq!(
        p.presets["test"],
        [
            url_option("resize", &["fit", "100", "200"]),
            url_option("sharpen", &["2"]),
        ]
    );
}

#[test]
fn parse_preset_invalid_string() {
    assert_eq!(
        error("resize:fit:100:200/sharpen:2"),
        "invalid preset string: resize:fit:100:200/sharpen:2"
    );
    assert_eq!(error("test=cb:a=b"), "invalid preset string: test=cb:a=b");
}

#[test]
fn parse_preset_empty_name() {
    assert_eq!(
        error("=resize:fit:100:200/sharpen:2"),
        "empty preset name: =resize:fit:100:200/sharpen:2"
    );
}

#[test]
fn parse_preset_empty_value() {
    assert_eq!(error("test="), "empty preset value: test=");
}

#[test]
fn parse_preset_invalid_value() {
    assert_eq!(
        error("test=resize:fit:100:200/sharpen:2/blur"),
        "invalid preset value: test=resize:fit:100:200/sharpen:2/blur"
    );
}

#[test]
fn parse_preset_empty_string() {
    assert!(new_parser("   ").unwrap().presets.is_empty());
}

#[test]
fn parse_preset_comment() {
    let p = new_parser("#  test=resize:fit:100:200/sharpen:2").unwrap();

    assert!(p.presets.is_empty());
}

#[test]
fn validate_presets() {
    let p = new_parser("test=resize:fit:100:200/sharpen:2").unwrap();

    assert!(!p.presets.is_empty());
}

#[test]
fn validate_presets_invalid() {
    assert_eq!(
        error("test=resize:fit:-1:-2/sharpen:2"),
        "error in preset `test`: Invalid width: -1 (expected positive number or 0)"
    );
}
