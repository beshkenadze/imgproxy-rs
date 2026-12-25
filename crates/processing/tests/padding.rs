//! Go `padding_test.go`.

mod common;

use common::{Case, Setup, check_all};

#[test]
fn padding() {
    check_all(
        [("0.5", (120, 80)), ("1", (240, 160)), ("2", (480, 320))].map(|(dpr, size)| {
            let case = Case {
                name: format!("TestPadding/TestPadding/dpr_{dpr}_pad_20_30_40_10"),
                // `enlarge:1` is for the DPR above 1.
                options: format!("dpr:{dpr}/padding:20:30:40:10/background:f00/enlarge:1"),
                image: "geometry.png".to_owned(),
                size,
                interpretation: None,
            };
            (Setup::default(), case)
        }),
    );
}
