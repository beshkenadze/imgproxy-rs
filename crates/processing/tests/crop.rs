//! Go `crop_test.go`.

mod common;

use std::io::Read;

use common::{Case, Setup, check_all, process_image};
use imgproxy_processing::GravityType::{self, *};

const IMAGE: &str = "geometry.png";

type Size = (i64, i64);

/// The options of Go `resizeFillGravityTestCase`, and of `cropTestCase`
/// without the general gravity.
#[derive(Clone, Copy)]
struct Options {
    gravity: GravityType,
    size: Size,
    offset: (f64, f64),
    /// 0 is not set.
    dpr: f64,
}

impl Options {
    /// `prefix` ends with the size.
    fn url_options(&self, prefix: &str, gravity_separator: &str) -> String {
        let (x, y) = self.offset;
        let mut s = format!("{prefix}{gravity_separator}{}", self.gravity);

        if self.offset != (0.0, 0.0) {
            s += &format!(":{x}:{y}");
        }
        if self.dpr != 0.0 {
            s += &format!("/dpr:{}", self.dpr);
        }

        s
    }

    /// The end of Go `String`.
    fn name_suffix(&self) -> String {
        let (x, y) = self.offset;
        let mut s = String::new();

        if self.offset != (0.0, 0.0) {
            s += &format!("_offset_{x:.6}_{y:.6}");
        }
        if self.dpr > 0.0 {
            s += &format!("_dpr_{}", self.dpr);
        }

        s
    }
}

fn case(name: String, options: String, size: Size) -> (Setup, Case) {
    let case = Case {
        name: format!("TestCrop/{name}"),
        options,
        image: IMAGE.to_owned(),
        size,
        interpretation: None,
    };
    (Setup::default(), case)
}

#[test]
fn resize_fill() {
    const WIDER: Size = (100, 26);
    const TALLER: Size = (26, 100);
    const NO_OFFSET: (f64, f64) = (0.0, 0.0);

    check_all(
        [
            // When the target has less vertical space.
            (Center, WIDER, NO_OFFSET, 0.0, WIDER),
            (North, WIDER, NO_OFFSET, 0.0, WIDER),
            (South, WIDER, NO_OFFSET, 0.0, WIDER),
            (NorthEast, WIDER, NO_OFFSET, 0.0, WIDER),
            (SouthEast, WIDER, NO_OFFSET, 0.0, WIDER),
            (SouthWest, WIDER, NO_OFFSET, 0.0, WIDER),
            (NorthWest, WIDER, NO_OFFSET, 0.0, WIDER),
            // When the target has less horizontal space.
            (Center, TALLER, NO_OFFSET, 0.0, TALLER),
            (East, TALLER, NO_OFFSET, 0.0, TALLER),
            (West, TALLER, NO_OFFSET, 0.0, TALLER),
            (NorthEast, TALLER, NO_OFFSET, 0.0, TALLER),
            (SouthEast, TALLER, NO_OFFSET, 0.0, TALLER),
            (SouthWest, TALLER, NO_OFFSET, 0.0, TALLER),
            (NorthWest, TALLER, NO_OFFSET, 0.0, TALLER),
            // With DPR.
            (Center, WIDER, NO_OFFSET, 2.0, (200, 52)),
            // With offsets.
            (North, WIDER, (0.0, 5.0), 0.0, WIDER),
            (North, WIDER, (0.0, 5.0), 0.5, (50, 13)),
            (North, WIDER, (0.0, 5.0), 2.0, (200, 52)),
            (North, TALLER, (5.0, 0.0), 0.0, TALLER),
            (North, TALLER, (5.0, 0.0), 0.5, (13, 50)),
            // The DPR does not change the output size: the result would be
            // larger than the input.
            (North, TALLER, (5.0, 0.0), 2.0, TALLER),
            // With relative offsets.
            (North, WIDER, (0.0, 0.1), 0.0, WIDER),
            (North, WIDER, (0.0, 0.1), 0.5, (50, 13)),
            (North, WIDER, (0.0, 0.1), 2.0, (200, 52)),
        ]
        .map(|(gravity, size, offset, dpr, out_size)| {
            let options = Options {
                gravity,
                size,
                offset,
                dpr,
            };
            let (width, height) = options.size;
            case(
                format!(
                    "TestResizeFill/resizeFill_{width}x{height}_gravity_{gravity}{}",
                    options.name_suffix()
                ),
                options.url_options(&format!("rs:fill:{width}:{height}"), "/g:"),
                out_size,
            )
        }),
    );
}

#[test]
fn crop() {
    const SIZE: Size = (50, 50);

    check_all(
        [
            (Center, (0.0, 0.0), 0.0, SIZE),
            (North, (0.0, 0.0), 0.0, SIZE),
            (South, (0.0, 0.0), 0.0, SIZE),
            (East, (0.0, 0.0), 0.0, SIZE),
            (West, (0.0, 0.0), 0.0, SIZE),
            (NorthEast, (0.0, 0.0), 0.0, SIZE),
            (NorthWest, (0.0, 0.0), 0.0, SIZE),
            (SouthEast, (0.0, 0.0), 0.0, SIZE),
            (SouthWest, (0.0, 0.0), 0.0, SIZE),
            // With offsets.
            (Center, (10.0, 0.0), 0.0, SIZE),
            (Center, (0.0, 10.0), 0.0, SIZE),
            (Center, (10.0, 10.0), 0.0, SIZE),
            // With relative offsets.
            (Center, (0.1, 0.0), 0.0, SIZE),
            (Center, (0.0, 0.1), 0.0, SIZE),
            (Center, (0.1, 0.1), 0.0, SIZE),
            // The DPR of 0.5 halves the size.
            (Center, (10.0, 10.0), 0.5, (25, 25)),
        ]
        .map(|(gravity, offset, dpr, out_size)| {
            let options = Options {
                gravity,
                size: SIZE,
                offset,
                dpr,
            };
            let (width, height) = options.size;
            case(
                format!(
                    "TestCrop/crop_gravity_{gravity}_crop_{width}x{height}{}",
                    options.name_suffix()
                ),
                options.url_options(&format!("crop:{width}:{height}"), ":"),
                out_size,
            )
        }),
    );
}

#[test]
fn crop_gravity_priority() {
    let process = |options| {
        let result = process_image(&Setup::default(), options, IMAGE).unwrap();
        let mut bytes = Vec::new();
        result.out_data.reader().read_to_end(&mut bytes).unwrap();
        bytes
    };

    let general = process("crop:50:50/gravity:no");
    let crop = process("crop:50:50:no");
    let both = process("crop:50:50:no/gravity:so");

    assert!(general == crop);
    assert!(general == both);
}
