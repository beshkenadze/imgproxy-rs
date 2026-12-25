//! One test, alone in its process: it starts and stops libvips.

mod common;

use common::{empty_env, fixture};
use imgproxy_imagetype::Type;
use imgproxy_vips::{Config, Image};

fn load() -> imgproxy_base::errctx::Result<Image> {
    let mut img = Image::new();
    img.load(fixture("test1.png"), Type::Png, 1.0, 0, 1)?;
    Ok(img)
}

#[test]
fn libvips_is_used_only_between_init_and_shutdown() {
    const NOT_RUNNING: &str = "vips is not running";

    assert_eq!(load().unwrap_err().to_string(), NOT_RUNNING);
    assert!(imgproxy_vips::health().is_err());
    assert!(!imgproxy_vips::supports_load(Type::Png));
    imgproxy_vips::cleanup();
    imgproxy_vips::shutdown();

    let bad = Config {
        avif_speed: 10,
        ..Config::default()
    };
    assert!(imgproxy_vips::init(bad, &empty_env()).is_err());
    assert!(load().is_err());

    imgproxy_vips::init(Config::default(), &empty_env()).unwrap();
    imgproxy_vips::init(Config::default(), &empty_env()).unwrap();
    assert!(imgproxy_vips::supports_load(Type::Png));
    imgproxy_vips::health().unwrap();

    let mut img = load().unwrap();
    // Refused: `img` is alive.
    imgproxy_vips::shutdown();
    img.copy_memory().unwrap();
    let encoded = img.save(Type::Png, 0).unwrap();
    drop(img);
    // Refused: `encoded` is alive.
    imgproxy_vips::shutdown();
    load().unwrap();
    drop(encoded);

    // A finished health check does not keep libvips in use.
    imgproxy_vips::health().unwrap();
    imgproxy_vips::shutdown();
    assert_eq!(load().unwrap_err().to_string(), NOT_RUNNING);
    assert!(imgproxy_vips::init(Config::default(), &empty_env()).is_err());
}
