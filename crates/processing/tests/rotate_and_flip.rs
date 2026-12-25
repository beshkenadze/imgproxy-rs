//! Go `rotate_and_flip_test.go`.

mod common;

use std::fs;

use common::{Setup, process_image, testdata};
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::Type;
use imgproxy_vips::{Image, Interpretation};

const IMAGES: i64 = 8;

/// Go `rotateAndFlipTestCase`.
#[derive(Clone, Copy)]
struct Options {
    rotate: i64,
    flip_h: bool,
    flip_v: bool,
    auto_rotate: bool,
}

impl Options {
    fn url_options(&self) -> String {
        let mut options = Vec::new();

        if self.rotate != 0 {
            options.push(format!("rotate:{}", self.rotate));
        }
        match (self.flip_h, self.flip_v) {
            (false, false) => {}
            (true, false) => options.push("flip:1".to_owned()),
            (false, true) => options.push("flip::1".to_owned()),
            (true, true) => options.push("flip:1:1".to_owned()),
        }
        if !self.auto_rotate {
            options.push("auto_rotate:0".to_owned());
        }

        options.join("/")
    }
}

/// The decoded image: what Go compares as an `ImageHash`, but with the shape
/// and without the conversion to RGBA.
#[derive(PartialEq)]
struct Pixels {
    width: i64,
    height: i64,
    bands: i64,
    interpretation: Interpretation,
    data: Vec<u8>,
}

fn decode(data: &ImageData) -> Pixels {
    let mut img = Image::new();
    img.load(data.reader(), data.format(), 1.0, 0, 1).unwrap();

    Pixels {
        width: img.width(),
        height: img.height(),
        bands: img.bands(),
        interpretation: img.interpretation(),
        data: img.write_to_memory().unwrap(),
    }
}

/// Go `processImg`. The reference files have a key of their own instead of
/// `test`, so `common::check_all` can't find them.
fn process(test: &str, img: i64, options: Options) -> Pixels {
    let Options {
        rotate,
        flip_h,
        flip_v,
        auto_rotate,
    } = options;

    let result = process_image(
        &Setup::default(),
        &options.url_options(),
        &format!("orientation-{img}.png"),
    )
    .unwrap();
    assert_eq!(result.out_data.format(), Type::Png);
    let actual = decode(&result.out_data);

    let file = format!(
        "go-reference/TestRotateAndFlip_{test}_\
         img-{img}_rotate-{rotate}_flip-{flip_h}_{flip_v}_ar-{auto_rotate}.png"
    );
    let reference = fs::read(testdata(&file)).unwrap_or_else(|err| panic!("{file}: {err}"));
    let expected = decode(&ImageData::from_bytes_with_format(Type::Png, reference));

    assert!(actual == expected, "the pixels differ from {file}");

    actual
}

fn collect_rotations_flips(test: &str, img: i64, auto_rotate: bool) -> Vec<Pixels> {
    let mut results = Vec::new();

    for rotate in [0, 90, 180, 270] {
        for flip_h in [false, true] {
            for flip_v in [false, true] {
                let options = Options {
                    rotate,
                    flip_h,
                    flip_v,
                    auto_rotate,
                };
                results.push(process(test, img, options));
            }
        }
    }

    results
}

fn assert_neighbours_differ(results: &[Pixels]) {
    for (i, pair) in results.windows(2).enumerate() {
        assert!(pair[0] != pair[1], "{i} and {} are equal", i + 1);
    }
}

#[test]
fn orientation_auto_rotate() {
    let process_all = |auto_rotate| -> Vec<_> {
        let options = Options {
            rotate: 0,
            flip_h: false,
            flip_v: false,
            auto_rotate,
        };
        (0..IMAGES)
            .map(|img| process("TestOrientationAutoRotate", img, options))
            .collect()
    };

    let results = process_all(false);
    for (i, result) in results.iter().enumerate() {
        assert!(*result == results[0], "image {i} differs from image 0");
    }

    assert_neighbours_differ(&process_all(true));
}

#[test]
fn rotate_flip() {
    let results: Vec<_> = (0..IMAGES)
        .map(|img| collect_rotations_flips("TestRotateFlip", img, false))
        .collect();

    for (n, result) in results.iter().enumerate() {
        assert!(*result == results[0], "image {n} differs from image 0");
        assert_neighbours_differ(result);
    }
}

#[test]
fn rotate_flip_auto_rotate() {
    let results: Vec<_> = (0..IMAGES)
        .map(|img| collect_rotations_flips("TestRotateFlipAutoRotate", img, true))
        .collect();

    for (n, result) in results.iter().enumerate() {
        if n > 0 {
            for (i, (a, b)) in results[0].iter().zip(result).enumerate() {
                assert!(a != b, "case {i} of image {n} is equal to image 0");
            }
        }
        assert_neighbours_differ(result);
    }
}
