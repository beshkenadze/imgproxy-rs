//! Go `strip_metadata_test.go`.

mod common;

use imgproxy_imagemeta_photoshop::{IPTC_KEY, PhotoshopMap};
use imgproxy_processing::strip_ps3;
use imgproxy_vips::Image;

#[test]
fn strip_ps3_drops_partially_invalid_iptc() {
    imgproxy_vips::init_for_tests();

    let data = common::read_image("test-images/png/png.png");
    let mut img = Image::new();
    img.load(data.reader(), data.format(), 1.0, 0, 1).unwrap();

    // A complete copyright notice followed by a caption whose declared length
    // exceeds the remaining bytes.
    let iptc_data = b"\x1c\x02\x74\x00\x03abc\x1c\x02\x78\x00\x0adef";
    let mut ps3_map = PhotoshopMap::default();
    ps3_map.0.insert(IPTC_KEY, iptc_data.to_vec());
    img.set_blob(c"iptc-data", &ps3_map.dump());

    assert_eq!(strip_ps3(&img), None);
}
