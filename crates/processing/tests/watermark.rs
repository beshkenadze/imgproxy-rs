//! Go `watermark_test.go`.

mod common;

use common::{Case, Setup, check_all};
use imgproxy_processing::GravityType::{self, *};

type Size = (i64, i64);

/// Go `watermarkTestCase`.
#[derive(Clone, Copy)]
struct Options {
    position: GravityType,
    opacity: f64,
    offset: (i64, i64),
    /// `Some(0.0)` is Go `explicitScale`.
    scale: Option<f64>,
    /// 0 is not set.
    dpr: f64,
}

impl Options {
    fn url_options(&self) -> String {
        // An empty argument is one that is not set.
        let offset = |value| match value {
            0 => String::new(),
            value => value.to_string(),
        };
        let mut s = format!(
            "watermark:{}:{}:{}:{}:{}",
            self.opacity,
            self.position,
            offset(self.offset.0),
            offset(self.offset.1),
            self.scale
                .map(|scale| scale.to_string())
                .unwrap_or_default(),
        )
        .trim_end_matches(':')
        .to_owned();

        if self.dpr != 0.0 {
            s += &format!("/dpr:{}", self.dpr);
        }

        s
    }

    /// Go `String`.
    fn name(&self) -> String {
        let (x, y) = self.offset;
        let mut s = format!("{}_opacity_{}", self.position, self.opacity);

        if self.offset != (0, 0) {
            s += &format!("_offset_{x}_{y}");
        }
        if let Some(scale) = self.scale {
            s += &format!("_scale_{scale}");
        }
        if self.dpr != 0.0 {
            s += &format!("_dpr_{}", self.dpr);
        }

        s
    }
}

fn case(test: &str, name: String, options: String, image: &str, size: Size) -> (Setup, Case) {
    let setup = Setup {
        watermark: Some("geometry.png"),
        ..Default::default()
    };
    let case = Case {
        name: format!("TestWatermark/{test}/{name}"),
        options,
        image: image.to_owned(),
        size,
        interpretation: None,
    };
    (setup, case)
}

#[test]
fn watermark() {
    const SIZE: Size = (1080, 902);
    const HALF: Size = (540, 451);

    check_all(
        [
            // All positions.
            (Center, 1.0, (0, 0), None, 0.0, SIZE),
            (North, 1.0, (0, 0), None, 0.0, SIZE),
            (East, 1.0, (0, 0), None, 0.0, SIZE),
            (South, 1.0, (0, 0), None, 0.0, SIZE),
            (West, 1.0, (0, 0), None, 0.0, SIZE),
            (NorthWest, 1.0, (0, 0), None, 0.0, SIZE),
            (NorthEast, 1.0, (0, 0), None, 0.0, SIZE),
            (SouthWest, 1.0, (0, 0), None, 0.0, SIZE),
            (SouthEast, 1.0, (0, 0), None, 0.0, SIZE),
            (Replicate, 1.0, (0, 0), None, 0.0, SIZE),
            // Offset.
            (North, 1.0, (50, 0), None, 0.0, SIZE),
            (North, 1.0, (0, 50), None, 0.0, SIZE),
            (North, 1.0, (50, 50), None, 0.0, SIZE),
            (North, 1.0, (50, 50), None, 0.5, HALF),
            (North, 1.0, (50, 50), None, 2.0, SIZE),
            (Replicate, 1.0, (50, 0), None, 0.0, SIZE),
            (Replicate, 1.0, (0, 50), None, 0.0, SIZE),
            (Replicate, 1.0, (50, 50), None, 0.0, SIZE),
            (Replicate, 1.0, (50, 50), None, 0.5, HALF),
            (Replicate, 1.0, (50, 50), None, 2.0, SIZE),
            // Opacity.
            (Replicate, 0.0, (0, 0), None, 0.0, SIZE),
            (Replicate, 0.5, (0, 0), None, 0.0, SIZE),
            // Scale. The explicit 0 must keep the size of the watermark. Go also
            // has a case with the implicit 0, the same as the one in the positions.
            (Replicate, 1.0, (0, 0), Some(0.0), 0.0, SIZE),
            (Replicate, 1.0, (0, 0), Some(0.5), 0.0, SIZE),
        ]
        .map(|(position, opacity, offset, scale, dpr, size)| {
            let options = Options {
                position,
                opacity,
                offset,
                scale,
                dpr,
            };
            case(
                "TestWatermark",
                options.name(),
                options.url_options() + "/format:png",
                "test-images/bmp/24-bpp.bmp",
                size,
            )
        }),
    );
}

#[test]
fn watermark_animation() {
    check_all([(0.5, (246, 115)), (2.0, (492, 229))].map(|(dpr, size)| {
        let options = Options {
            position: NorthWest,
            opacity: 0.5,
            offset: (10, 20),
            scale: None,
            dpr,
        };
        case(
            "TestWatermarkAnimation",
            options.name(),
            options.url_options(),
            "test-images/gif/gif.gif",
            size,
        )
    }));
}
