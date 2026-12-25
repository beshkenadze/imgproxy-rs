//! Go `processing_test.go`.

mod common;

use std::fmt::Write;

use common::{Case, Setup, check_all, process_image};
use imgproxy_processing::ResizeType;

/// Go `sizeTestCase`.
#[derive(Clone, Copy, Default)]
struct Options {
    limit: i64,
    size: (i64, i64),
    resizing_type: ResizeType,
    enlarge: bool,
    extend: bool,
    extend_ar: bool,
    /// Top, right, bottom, left.
    padding: [i64; 4],
    rotate: i64,
}

impl Options {
    fn url_options(&self) -> String {
        let (width, height) = self.size;
        let mut s = format!("resize:{}:{width}:{height}", self.resizing_type);

        if self.limit > 0 {
            write!(s, "/max_result_dimension:{}", self.limit).unwrap();
        }
        if self.enlarge {
            s += "/enlarge:1";
        }
        if self.extend {
            s += "/extend:1";
        }
        if self.extend_ar {
            s += "/extend_aspect_ratio:1";
        }
        if self.rotate != 0 {
            write!(s, "/rotate:{}", self.rotate).unwrap();
        }
        if self.padding != [0; 4] {
            let [top, right, bottom, left] = self.padding;
            write!(s, "/padding:{top}:{right}:{bottom}:{left}").unwrap();
        }

        s
    }

    /// Go `String`.
    fn name(&self) -> String {
        let (width, height) = self.size;
        let mut s = format!("{}:{width}x{height}", self.resizing_type);

        if self.limit > 0 {
            write!(s, ":limit:{}", self.limit).unwrap();
        }
        if self.enlarge {
            s += "_en:true";
        }
        if self.extend {
            s += "_ex:true";
        }
        if self.extend_ar {
            s += "_exAR:true";
        }
        if self.rotate != 0 {
            write!(s, "_rotate:{}", self.rotate).unwrap();
        }
        if self.padding != [0; 4] {
            let [top, right, bottom, left] = self.padding;
            write!(s, "_padding:{top}x{right}x{bottom}x{left}").unwrap();
        }

        s
    }
}

type Size = (i64, i64);

fn case(test: &str, name: &str, options: &Options, size: Size) -> (Setup, Case) {
    let case = Case {
        name: format!("TestProcessing/{test}/{name}"),
        options: options.url_options(),
        image: "geometry.png".to_owned(),
        size,
        interpretation: None,
    };
    (Setup::default(), case)
}

/// `sizes` are the requested size and the size of the result.
fn check_sizes(test: &str, options: Options, sizes: &[(Size, Size)]) {
    check_all(sizes.iter().map(|&(size, out_size)| {
        let options = Options { size, ..options };
        case(test, &format!("{}x{}", size.0, size.1), &options, out_size)
    }));
}

#[test]
fn resize_to_fit() {
    check_sizes(
        "TestResizeToFit",
        Options {
            resizing_type: ResizeType::Fit,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 25)),
            ((50, 20), (40, 20)),
            ((20, 50), (20, 10)),
            ((300, 300), (200, 100)),
            ((300, 50), (100, 50)),
            ((100, 300), (100, 50)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 100)),
            ((300, 0), (200, 100)),
        ],
    );
}

#[test]
fn resize_to_fit_enlarge() {
    check_sizes(
        "TestResizeToFitEnlarge",
        Options {
            resizing_type: ResizeType::Fit,
            enlarge: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 25)),
            ((50, 20), (40, 20)),
            ((20, 50), (20, 10)),
            ((300, 300), (300, 150)),
            ((300, 125), (250, 125)),
            ((250, 300), (250, 125)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (400, 200)),
            ((300, 0), (300, 150)),
        ],
    );
}

#[test]
fn resize_to_fit_extend() {
    check_sizes(
        "TestResizeToFitExtend",
        Options {
            resizing_type: ResizeType::Fit,
            extend: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (300, 300)),
            ((300, 125), (300, 125)),
            ((250, 300), (250, 300)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 200)),
            ((300, 0), (300, 100)),
        ],
    );
}

#[test]
fn resize_to_fit_extend_ar() {
    check_sizes(
        "TestResizeToFitExtendAR",
        Options {
            resizing_type: ResizeType::Fit,
            extend_ar: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (200, 200)),
            ((300, 125), (240, 100)),
            ((250, 500), (200, 400)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 100)),
            ((300, 0), (200, 100)),
        ],
    );
}

#[test]
fn resize_to_fill() {
    check_sizes(
        "TestResizeToFill",
        Options {
            resizing_type: ResizeType::Fill,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (200, 100)),
            ((300, 50), (200, 50)),
            ((100, 300), (100, 100)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 100)),
            ((300, 0), (200, 100)),
        ],
    );
}

#[test]
fn resize_to_fill_enlarge() {
    check_sizes(
        "TestResizeToFillEnlarge",
        Options {
            resizing_type: ResizeType::Fill,
            enlarge: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (300, 300)),
            ((300, 125), (300, 125)),
            ((250, 300), (250, 300)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (400, 200)),
            ((300, 0), (300, 150)),
        ],
    );
}

#[test]
fn resize_to_fill_extend() {
    check_sizes(
        "TestResizeToFillExtend",
        Options {
            resizing_type: ResizeType::Fill,
            extend: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (300, 300)),
            ((300, 125), (300, 125)),
            ((250, 300), (250, 300)),
            ((300, 50), (300, 50)),
            ((100, 300), (100, 300)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 200)),
            ((300, 0), (300, 100)),
        ],
    );
}

#[test]
fn resize_to_fill_extend_ar() {
    check_sizes(
        "TestResizeToFillExtendAR",
        Options {
            resizing_type: ResizeType::Fill,
            extend_ar: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (200, 200)),
            ((300, 125), (240, 100)),
            ((250, 500), (200, 400)),
            ((300, 50), (300, 50)),
            ((100, 300), (100, 300)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 100)),
            ((300, 0), (200, 100)),
        ],
    );
}

#[test]
fn resize_to_fill_down() {
    check_sizes(
        "TestResizeToFillDown",
        Options {
            resizing_type: ResizeType::FillDown,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (100, 100)),
            ((300, 125), (200, 83)),
            ((250, 300), (83, 100)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 100)),
            ((300, 0), (200, 100)),
        ],
    );
}

#[test]
fn resize_to_fill_down_enlarge() {
    check_sizes(
        "TestResizeToFillDownEnlarge",
        Options {
            resizing_type: ResizeType::FillDown,
            enlarge: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (300, 300)),
            ((300, 125), (300, 125)),
            ((250, 300), (250, 300)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (400, 200)),
            ((300, 0), (300, 150)),
        ],
    );
}

#[test]
fn resize_to_fill_down_extend() {
    check_sizes(
        "TestResizeToFillDownExtend",
        Options {
            resizing_type: ResizeType::FillDown,
            extend: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (300, 300)),
            ((300, 125), (300, 125)),
            ((250, 300), (250, 300)),
            ((300, 50), (300, 50)),
            ((100, 300), (100, 300)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 200)),
            ((300, 0), (300, 100)),
        ],
    );
}

#[test]
fn resize_to_fill_down_extend_ar() {
    check_sizes(
        "TestResizeToFillDownExtendAR",
        Options {
            resizing_type: ResizeType::FillDown,
            extend_ar: true,
            ..Default::default()
        },
        &[
            ((50, 50), (50, 50)),
            ((50, 20), (50, 20)),
            ((20, 50), (20, 50)),
            ((300, 300), (100, 100)),
            ((300, 125), (200, 83)),
            ((250, 300), (83, 100)),
            ((0, 50), (100, 50)),
            ((50, 0), (50, 25)),
            ((0, 200), (200, 100)),
            ((300, 0), (200, 100)),
        ],
    );
}

#[test]
fn result_size_limit() {
    let cases = [
        (
            Options {
                limit: 1000,
                size: (100, 100),
                resizing_type: ResizeType::Fit,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 50,
                size: (100, 100),
                resizing_type: ResizeType::Fit,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 50,
                size: (0, 0),
                resizing_type: ResizeType::Fit,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 100,
                size: (0, 100),
                resizing_type: ResizeType::Fit,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 50,
                size: (150, 0),
                resizing_type: ResizeType::Fit,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1000),
                resizing_type: ResizeType::Fit,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1000),
                resizing_type: ResizeType::Fit,
                enlarge: true,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 2000),
                resizing_type: ResizeType::Fit,
                extend: true,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 2000),
                resizing_type: ResizeType::Fit,
                extend_ar: true,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (100, 150),
                resizing_type: ResizeType::Fit,
                rotate: 90,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (0, 0),
                resizing_type: ResizeType::Fit,
                rotate: 90,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 200,
                size: (100, 100),
                resizing_type: ResizeType::Fit,
                padding: [100, 200, 300, 400],
                ..Default::default()
            },
            (200, 129),
        ),
        (
            Options {
                limit: 1000,
                size: (100, 100),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (100, 100),
        ),
        (
            Options {
                limit: 50,
                size: (100, 100),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (50, 50),
        ),
        (
            Options {
                limit: 50,
                size: (1000, 50),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (50, 13),
        ),
        (
            Options {
                limit: 50,
                size: (100, 1000),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (50, 50),
        ),
        (
            Options {
                limit: 50,
                size: (0, 0),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 100,
                size: (0, 100),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 50,
                size: (150, 0),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1000),
                resizing_type: ResizeType::Fill,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1000),
                resizing_type: ResizeType::Fill,
                enlarge: true,
                ..Default::default()
            },
            (100, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 2000),
                resizing_type: ResizeType::Fill,
                extend: true,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 2000),
                resizing_type: ResizeType::Fill,
                extend_ar: true,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (100, 150),
                resizing_type: ResizeType::Fill,
                rotate: 90,
                ..Default::default()
            },
            (67, 100),
        ),
        (
            Options {
                limit: 100,
                size: (0, 0),
                resizing_type: ResizeType::Fill,
                rotate: 90,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 200,
                size: (100, 100),
                resizing_type: ResizeType::Fill,
                padding: [100, 200, 300, 400],
                ..Default::default()
            },
            (200, 144),
        ),
        (
            Options {
                limit: 1000,
                size: (100, 100),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (100, 100),
        ),
        (
            Options {
                limit: 50,
                size: (100, 100),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (50, 50),
        ),
        (
            Options {
                limit: 50,
                size: (1000, 50),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (50, 3),
        ),
        (
            Options {
                limit: 50,
                size: (100, 1000),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (5, 50),
        ),
        (
            Options {
                limit: 50,
                size: (0, 0),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 100,
                size: (0, 100),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (100, 50),
        ),
        (
            Options {
                limit: 50,
                size: (150, 0),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (50, 25),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1000),
                resizing_type: ResizeType::FillDown,
                ..Default::default()
            },
            (100, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1000),
                resizing_type: ResizeType::FillDown,
                enlarge: true,
                ..Default::default()
            },
            (100, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 2000),
                resizing_type: ResizeType::FillDown,
                extend: true,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 2000),
                resizing_type: ResizeType::FillDown,
                extend_ar: true,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 100,
                size: (1000, 1500),
                resizing_type: ResizeType::FillDown,
                rotate: 90,
                ..Default::default()
            },
            (67, 100),
        ),
        (
            Options {
                limit: 100,
                size: (0, 0),
                resizing_type: ResizeType::FillDown,
                rotate: 90,
                ..Default::default()
            },
            (50, 100),
        ),
        (
            Options {
                limit: 200,
                size: (100, 100),
                resizing_type: ResizeType::FillDown,
                padding: [100, 200, 300, 400],
                ..Default::default()
            },
            (200, 144),
        ),
        (
            Options {
                limit: 200,
                size: (1000, 1000),
                resizing_type: ResizeType::FillDown,
                padding: [100, 200, 300, 400],
                ..Default::default()
            },
            (200, 144),
        ),
    ];

    check_all(
        cases.map(|(options, size)| case("TestResultSizeLimit", &options.name(), &options, size)),
    );
}

#[test]
fn image_resolution_too_large() {
    let err = process_image(
        &Setup::default(),
        "max_src_resolution:0.00001",
        "geometry.png",
    )
    .unwrap_err();
    assert_eq!(err.status_code(), 422);
}

#[test]
fn image_too_many_bands() {
    let err = process_image(&Setup::default(), "", "tiff-6-bands.tif@png").unwrap_err();
    assert_eq!(err.status_code(), 422);
}

#[test]
fn image_max_bands_allowed() {
    process_image(&Setup::default(), "", "tiff-5-bands.tif@png").unwrap();
}
