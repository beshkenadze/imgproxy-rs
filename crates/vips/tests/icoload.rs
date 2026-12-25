//! Go `icoload_test.go`.

mod common;

use common::{fixture, init_for_errors};
use imgproxy_imagetype::Type;
use imgproxy_vips::Image;

#[test]
fn ico_load_invalid() {
    let _lock = init_for_errors();

    for (name, message) in [
        ("ico-bad1.ico", "ICO image data is too large"),
        ("ico-bad2.ico", "ICO image data is too small"),
        ("ico-bad3.ico", "ICO image data is too large"),
        ("ico-bad4.ico", "ICO image data is too small"),
        ("ico-bmp-bad-header-len.ico", "unexpected BMP header length"),
        (
            "ico-bmp-width-overflow.ico",
            "unable to load ICO image as BMP",
        ),
        ("ico-bmp-numcolors-overflow.ico", "invalid BMP palette size"),
    ] {
        let err = Image::new()
            .load(fixture(name), Type::Ico, 1.0, 0, 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains(message), "{name}: {err}");
    }
}
