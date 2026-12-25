//! Go `flatten_test.go`.

mod common;

use common::{Case, Setup, check_all};
use imgproxy_imagetype::Type::{self, Jpeg, Png};
use imgproxy_processing::Config;
use imgproxy_vips::Interpretation;

const RED: Option<&str> = Some("255:0:0");
const GRAY: Option<&str> = Some("127:127:127");

const BMP_32: &str = "bmp/32-bpp-with-alpha.bmp";
const PNG_8: &str = "png/8-bpp.png";
const PNG_16: &str = "png/16-bpp.png";
const PNG_8_GRAY: &str = "png/8-bpp-grayscale.png";
const PNG_16_GRAY: &str = "png/16-bpp-grayscale.png";

type TestCase = (
    &'static str,
    &'static str,
    Option<&'static str>,
    Type,
    Option<Interpretation>,
);

#[test]
fn background() {
    use Interpretation as I;

    let cases: [TestCase; 12] = [
        ("32-bpp-red-jpeg", BMP_32, RED, Jpeg, None),
        ("32-bpp-red-png", BMP_32, RED, Png, None),
        ("32-bpp-none-jpeg", BMP_32, None, Jpeg, None),
        ("32-bpp-none-png", BMP_32, None, Png, None),
        // An RGB16 source stays RGB16.
        ("16-bpp-gray-rgb16", PNG_16, GRAY, Png, Some(I::RGB16)),
        ("16-bpp-red-rgb16", PNG_16, RED, Png, Some(I::RGB16)),
        // A grayscale source stays grayscale with a gray color and becomes RGB
        // with a red one.
        (
            "8-bpp-grayscale-gray-bw",
            PNG_8_GRAY,
            GRAY,
            Png,
            Some(I::BW),
        ),
        (
            "8-bpp-grayscale-red-srgb",
            PNG_8_GRAY,
            RED,
            Png,
            Some(I::SRGB),
        ),
        (
            "16-bpp-grayscale-gray-grey16",
            PNG_16_GRAY,
            GRAY,
            Png,
            Some(I::GREY16),
        ),
        (
            "16-bpp-grayscale-red-rgb16",
            PNG_16_GRAY,
            RED,
            Png,
            Some(I::RGB16),
        ),
        // An 8-bit RGB source stays sRGB.
        ("8-bpp-gray-srgb", PNG_8, GRAY, Png, Some(I::SRGB)),
        ("8-bpp-red-srgb", PNG_8, RED, Png, Some(I::SRGB)),
    ];

    check_all(
        cases.map(|(name, image, background, format, interpretation)| {
            let setup = Setup {
                processing: Config {
                    preserve_hdr: true,
                    ..Default::default()
                },
                watermark: None,
            };

            let mut options = format!("resize:fill:300:300/enlarge:1/padding:100/format:{format}");
            if let Some(background) = background {
                options += &format!("/background:{background}");
            }

            let case = Case {
                name: format!("TestFlatten/TestBackground/{name}"),
                options,
                image: format!("test-images/{image}"),
                size: (500, 500),
                interpretation,
            };
            (setup, case)
        }),
    );
}
