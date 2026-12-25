//! Go `extend_test.go`.

mod common;

use common::{Case, Setup, check_all};
use imgproxy_processing::GravityType::*;

type Size = (i64, i64);

/// Go runs the same gravities, offsets and DPRs for both options. `half_size`
/// is the size of the result with the DPR of 0.5.
fn check(test: &str, name: &str, option: &str, size: Size, out_size: Size, half_size: Size) {
    let (width, height) = size;

    check_all(
        [
            (Center, (0.0, 0.0), 0.0),
            (North, (0.0, 0.0), 0.0),
            (South, (0.0, 0.0), 0.0),
            (East, (0.0, 0.0), 0.0),
            (West, (0.0, 0.0), 0.0),
            (NorthEast, (0.0, 0.0), 0.0),
            (SouthEast, (0.0, 0.0), 0.0),
            (SouthWest, (0.0, 0.0), 0.0),
            (NorthWest, (0.0, 0.0), 0.0),
            // With offsets.
            (North, (0.0, 5.0), 0.0),
            (North, (0.0, 5.0), 0.5),
            (North, (0.0, 5.0), 2.0),
            (East, (5.0, 0.0), 0.0),
            (East, (5.0, 0.0), 0.5),
            (East, (5.0, 0.0), 2.0),
            // With relative offsets.
            (North, (0.0, 0.1), 0.0),
            (North, (0.0, 0.1), 0.5),
            (North, (0.0, 0.1), 2.0),
        ]
        .map(|(gravity, (x, y), dpr)| {
            let mut name = format!("TestExtend/{test}/{name}_{width}x{height}_gravity_{gravity}");
            let mut options = format!("width:{width}/height:{height}/{option}:1:{gravity}");

            if (x, y) != (0.0, 0.0) {
                name += &format!("_offset_{x:.6}_{y:.6}");
                options += &format!(":{x}:{y}");
            }
            if dpr != 0.0 {
                name += &format!("_dpr_{dpr}");
                options += &format!("/dpr:{dpr}");
            }

            let case = Case {
                name,
                options,
                image: "geometry.png".to_owned(),
                size: if dpr == 0.5 { half_size } else { out_size },
                interpretation: None,
            };
            (Setup::default(), case)
        }),
    );
}

#[test]
fn extend() {
    let size = (500, 500);
    check("TestExtend", "extend", "extend", size, size, (250, 250));
}

#[test]
fn extend_aspect_ratio() {
    check(
        "TestExtendAspectRatio",
        "extendAr",
        "extend_aspect_ratio",
        (300, 600),
        (200, 400),
        (150, 300),
    );
}
