//! Go `apply_filters_test.go`.

mod common;

use common::{Case, Setup, check_all};

#[test]
fn effects() {
    check_all(
        [
            (10, 0, 0, "blur_10.000000"),
            (0, 10, 0, "sharpen_10.000000"),
            (0, 0, 10, "pixelate_10"),
            (10, 10, 10, "blur_10.000000_sharpen_10.000000_pixelate_10"),
        ]
        .map(|(blur, sharpen, pixelate, name)| {
            let case = Case {
                name: format!("TestApplyFilters/TestEffects/{name}"),
                options: format!("blur:{blur}/sharpen:{sharpen}/pixelate:{pixelate}"),
                image: "test-images/png/png.png".to_owned(),
                size: (400, 400),
                interpretation: None,
            };
            (Setup::default(), case)
        }),
    );
}
