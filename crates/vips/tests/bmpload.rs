//! Go `bmpload_test.go`.

mod common;

use common::{fixture, init, init_for_errors};
use imgproxy_base::errctx::Result;
use imgproxy_imagetype::Type;
use imgproxy_vips::Image;

/// The loader is lazy: copying to memory forces the pixel decoding.
fn load_and_decode(name: &str) -> Result<()> {
    let mut img = Image::new();
    img.load(fixture(name), Type::Bmp, 1.0, 0, 1)?;
    img.copy_memory()
}

struct Decoded {
    width: usize,
    channels: usize,
    data: Vec<u8>,
}

impl Decoded {
    fn pixel(&self, x: usize, y: usize) -> &[u8] {
        let start = (y * self.width + x) * self.channels;
        &self.data[start..start + self.channels]
    }

    /// Red, green and blue; a gray sample stands for all three.
    fn rgb(&self, x: usize, y: usize) -> [u8; 3] {
        match *self.pixel(x, y) {
            [v] | [v, _] => [v; 3],
            [r, g, b, ..] => [r, g, b],
            [] => unreachable!(),
        }
    }
}

fn save_as_png(name: &str) -> Decoded {
    let mut img = Image::new();
    img.load(fixture(name), Type::Bmp, 1.0, 0, 1).unwrap();
    let out = img.save(Type::Png, 0).unwrap();

    let mut decoder = png::Decoder::new(std::io::Cursor::new(&out[..]));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();

    assert_eq!(i64::from(info.width), img.width());
    assert_eq!(i64::from(info.height), img.height());

    Decoded {
        width: info.width as usize,
        channels: info.color_type.samples(),
        data,
    }
}

/// A 1x1 image whose absolute run contains 255 pixels plus a padding byte, so
/// the loader has to read 256 bytes into the row buffer.
#[test]
fn bmp_rle8_absolute_run_exceeds_width() {
    init();
    load_and_decode("bmp-rle8-overlong-run.bmp").unwrap();
}

/// Dimensions that used to overflow the row buffer size computation
/// (GHSA-c4f2-mxv4-6fp5).
#[test]
fn bmp_load_invalid_dimensions() {
    let _lock = init_for_errors();

    for name in [
        "bmp-width-overflow.bmp",
        "bmp-width-int-max.bmp",
        "bmp-width-too-large.bmp",
        "bmp-height-int-min.bmp",
        "bmp-area-too-large.bmp",
        "bmp-32bpp-overflow.bmp",
        "bmp-height-bottom-up-too-tall.bmp",
    ] {
        let err = load_and_decode(name).unwrap_err().to_string();
        assert!(
            err.contains("unsupported BMP image dimensions"),
            "{name}: {err}"
        );
    }
}

/// bpp=40 used to cause a heap buffer overflow.
#[test]
fn bmp_load_unsupported_bit_depth() {
    let _lock = init_for_errors();

    let err = load_and_decode("bmp-invalid-bpp.bmp")
        .unwrap_err()
        .to_string();
    assert!(err.contains("unsupported bit depth"), "{err}");
}

/// The source pixels are 0x7FFF, white in RGB555.
#[test]
fn bmp_load_16bit_rgb555() {
    init();

    for name in [
        "bmp-16bpp-rgb555-bi_rgb.bmp",
        "bmp-16bpp-rgb555-bitfields.bmp",
    ] {
        let png = save_as_png(name);
        let pixels = png.data.len() / png.channels;
        assert!(pixels > 0);
        for i in 0..pixels {
            let rgb = png.rgb(i % png.width, i / png.width);
            assert!(rgb.iter().all(|&c| c >= 248), "{name}: {rgb:?}");
        }
    }
}

/// RLE8 MOVE_TO with dy > 0 must move exactly dy lines down from the current
/// one. The image is bottom-up, so stream rows 0 and 2 are image rows 3 and 1.
#[test]
fn bmp_load_rle8_move_to_dy() {
    init();

    let png = save_as_png("bmp-rle8-move-to.bmp");
    let red: Vec<u8> = (0..4).map(|y| png.rgb(0, y)[0]).collect();
    assert_eq!(red, [0x00, 0x50, 0x00, 0x38]);
}
