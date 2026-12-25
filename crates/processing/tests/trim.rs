//! Go `trim_test.go`.

mod common;

use common::{Case, Setup, check_all};

type Size = (i64, i64);

/// Go `trimTestCase`.
#[derive(Clone, Copy, Default)]
struct Options {
    threshold: i64,
    color: Option<&'static str>,
    equal_hor: bool,
    equal_ver: bool,
}

impl Options {
    fn url_options(&self) -> String {
        format!(
            "trim:{}:{}:{}:{}",
            self.threshold,
            self.color.unwrap_or_default(),
            if self.equal_hor { "1" } else { "" },
            if self.equal_ver { "1" } else { "" },
        )
        .trim_end_matches(':')
        .to_owned()
    }

    /// Go `String`.
    fn name(&self) -> String {
        let mut s = format!("trim_threshold_{}", self.threshold);

        if let Some(color) = self.color {
            s += &format!("_color_#{color}");
        }
        if self.equal_hor {
            s += "_equalHor";
        }
        if self.equal_ver {
            s += "_equalVer";
        }

        s
    }
}

fn threshold(threshold: i64) -> Options {
    Options {
        threshold,
        ..Default::default()
    }
}

fn check(test: &str, image: &str, cases: &[(Options, Size)]) {
    check_all(cases.iter().map(|(options, size)| {
        let case = Case {
            name: format!("TestTrim/{test}/{}", options.name()),
            options: options.url_options(),
            image: image.to_owned(),
            size: *size,
            interpretation: None,
        };
        (Setup::default(), case)
    }));
}

#[test]
fn trim_threshold() {
    let equal = |equal_hor, equal_ver| Options {
        equal_hor,
        equal_ver,
        ..threshold(5)
    };
    let red = Options {
        color: Some("ff0000"),
        ..Default::default()
    };

    check(
        "TestThreshold",
        "trim1.png",
        &[
            (threshold(5), (320, 220)),
            (threshold(100), (290, 190)),
            (threshold(150), (260, 160)),
            (threshold(200), (230, 130)),
            (threshold(220), (200, 100)),
            (red, (350, 250)),
            (equal(true, false), (330, 220)),
            (equal(false, true), (320, 230)),
            (equal(true, true), (330, 230)),
        ],
    );
}

fn color(color: &'static str) -> Options {
    Options {
        color: Some(color),
        ..threshold(1)
    }
}

#[test]
fn trim_color() {
    check(
        "TestColor",
        "trim2.png",
        &[
            (threshold(1), (200, 170)),
            (color("ff0000"), (200, 170)),
            (color("0000ff"), (200, 130)),
            (color("ffffff"), (200, 200)),
        ],
    );
}

#[test]
fn trim_alpha() {
    check("TestAlpha", "trim3.png", &[(color("ff00ff"), (200, 130))]);
}
