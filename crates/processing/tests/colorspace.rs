//! Go `colorspace_test.go`.

mod common;

use common::{Case, Setup, check_all};
use imgproxy_imagetype::Type;
use imgproxy_processing::Config;
use imgproxy_vips::Interpretation;

const PNG_8: &str = "test-images/png/8-bpp.png";
const PNG_16: &str = "test-images/png/16-bpp.png";
const PNG_8_GRAY: &str = "test-images/png/8-bpp-grayscale.png";
const PNG_16_GRAY: &str = "test-images/png/16-bpp-grayscale.png";
const PNG_16_LINEAR: &str = "test-images/png/16-bpp-linear.png";
const TIFF_8: &str = "test-images/tiff/8-bpp.tiff";
const TIFF_16: &str = "test-images/tiff/16-bpp.tiff";
const TIFF_8_GRAY: &str = "test-images/tiff/8-bpp-grayscale.tiff";
const TIFF_16_GRAY: &str = "test-images/tiff/16-bpp-grayscale.tiff";
const TIFF_32_LINEAR: &str = "test-images/tiff/32-bpp-linear.tiff";

fn setup(preserve_hdr: bool) -> Setup {
    Setup {
        processing: Config {
            preserve_hdr,
            ..Default::default()
        },
        watermark: None,
    }
}

fn case(name: String, image: &str, format: Type, interpretation: Interpretation) -> Case {
    Case {
        name: format!("TestColorspace/{name}"),
        options: format!("resize:fill:100:100/enlarge:1/format:{format}"),
        image: image.to_owned(),
        size: (100, 100),
        interpretation: Some(interpretation),
    }
}

#[test]
fn colorspace() {
    use Interpretation as I;

    check_all(
        [
            ("8-bpp-png-srgb", PNG_8, Type::Png, I::SRGB),
            ("16-bpp-png-rgb16", PNG_16, Type::Png, I::RGB16),
            ("16-bpp-png-jpeg-srgb", PNG_16, Type::Jpeg, I::SRGB),
            ("8-bpp-tiff-srgb", TIFF_8, Type::Png, I::SRGB),
            ("16-bpp-tiff-rgb16", TIFF_16, Type::Png, I::RGB16),
            ("8-bpp-grayscale-png-bw", PNG_8_GRAY, Type::Png, I::BW),
            (
                "16-bpp-grayscale-png-grey16",
                PNG_16_GRAY,
                Type::Png,
                I::GREY16,
            ),
            (
                "16-bpp-grayscale-png-jpeg-bw",
                PNG_16_GRAY,
                Type::Jpeg,
                I::BW,
            ),
            ("8-bpp-grayscale-tiff-bw", TIFF_8_GRAY, Type::Png, I::BW),
            (
                "16-bpp-grayscale-tiff-grey16",
                TIFF_16_GRAY,
                Type::Png,
                I::GREY16,
            ),
        ]
        .map(|(name, image, format, interpretation)| {
            let name = format!("TestColorspace/{name}");
            (setup(true), case(name, image, format, interpretation))
        }),
    );
}

#[test]
fn linear_colorspace() {
    use Interpretation as I;

    check_all(
        [
            (
                "16-bpp-linear-png-rgb16",
                PNG_16_LINEAR,
                Type::Png,
                I::RGB16,
            ),
            (
                "32-bpp-linear-tiff-rgb16",
                TIFF_32_LINEAR,
                Type::Png,
                I::RGB16,
            ),
            (
                "16-bpp-linear-png-jpeg-srgb",
                PNG_16_LINEAR,
                Type::Jpeg,
                I::SRGB,
            ),
            ("8-bpp-png-jpeg-srgb", PNG_8, Type::Jpeg, I::SRGB),
        ]
        .map(|(name, image, format, interpretation)| {
            let mut setup = setup(true);
            setup.processing.use_linear_colorspace = true;
            let name = format!("TestLinearColorspace/{name}_linear");
            (setup, case(name, image, format, interpretation))
        }),
    );
}

#[test]
fn downscale_hdr() {
    use Interpretation as I;

    check_all(
        [
            ("16-bpp-png-srgb", PNG_16, I::SRGB),
            ("16-bpp-tiff-srgb", TIFF_16, I::SRGB),
            ("16-bpp-grayscale-png-bw", PNG_16_GRAY, I::BW),
            ("16-bpp-grayscale-tiff-bw", TIFF_16_GRAY, I::BW),
        ]
        .map(|(name, image, interpretation)| {
            let name = format!("TestDownscaleHDR/{name}_no_preserve_hdr");
            (setup(false), case(name, image, Type::Png, interpretation))
        }),
    );
}

#[test]
fn watermark_colorspace() {
    use Interpretation as I;

    check_all(
        [
            ("8-bpp-wm-16-bpp-srgb", PNG_8, PNG_16, I::SRGB),
            (
                "8-bpp-wm-16-bpp-grayscale-srgb",
                PNG_8,
                PNG_16_GRAY,
                I::SRGB,
            ),
            (
                "8-bpp-grayscale-wm-16-bpp-grayscale-bw",
                PNG_8_GRAY,
                PNG_16_GRAY,
                I::BW,
            ),
            (
                "16-bpp-grayscale-wm-8-bpp-grayscale-grey16",
                PNG_16_GRAY,
                PNG_8_GRAY,
                I::GREY16,
            ),
            (
                "16-bpp-grayscale-wm-16-bpp-rgb16",
                PNG_16_GRAY,
                PNG_16,
                I::RGB16,
            ),
            (
                "16-bpp-grayscale-wm-8-bpp-rgb16",
                PNG_16_GRAY,
                PNG_8,
                I::RGB16,
            ),
        ]
        .map(|(name, image, watermark, interpretation)| {
            let setup = Setup {
                watermark: Some(watermark),
                ..setup(true)
            };
            let name = format!("TestWatermarkColorspace/{name}");
            let mut case = case(name, image, Type::Png, interpretation);
            case.options += "/watermark:0.5";
            (setup, case)
        }),
    );
}

#[test]
fn preserve_hdr_option_override() {
    use Interpretation as I;

    check_all(
        [
            ("option-true-overrides-config-false", true, I::RGB16),
            ("option-false-overrides-config-true", false, I::SRGB),
        ]
        .map(|(name, preserve_hdr, interpretation)| {
            let name = format!("TestPreserveHDROptionOverride/{name}");
            let mut case = case(name, PNG_16, Type::Png, interpretation);
            case.options += &format!("/preserve_hdr:{preserve_hdr}");
            (setup(!preserve_hdr), case)
        }),
    );
}
