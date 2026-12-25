//! Go `suite_test.go` without the HTTP server: the options come from the same
//! option strings, and the output is compared with the output of the Go code.

// Not every test binary uses every item.
#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use http::HeaderMap;
use imgproxy_auximageprovider::Provider;
use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::detect;
use imgproxy_options::Options;
use imgproxy_options_parser::{self as parser, Parser};
use imgproxy_processing::{Config, ProcessingResult, Processor};
use imgproxy_security::{self as security, Checker};
use imgproxy_server::Context;
use imgproxy_vips::{Image, Interpretation};

/// The configuration that a Go test changes with `s.Config()`.
#[derive(Clone, Default)]
pub struct Setup {
    pub processing: Config,
    /// The path of the watermark image in the test data.
    pub watermark: Option<&'static str>,
}

/// Go `testCase`.
#[derive(Clone)]
pub struct Case {
    /// The full Go test name, `TestCrop/TestCrop/<case>`.
    pub name: String,
    /// The options part of the URL; may be empty.
    pub options: String,
    /// The path of the source image in the test data. As in a plain URL, an
    /// extension can follow after `@`.
    pub image: String,
    pub size: (i64, i64),
    /// `None` skips the check, like `InterpretationMultiBand` in Go.
    pub interpretation: Option<Interpretation>,
}

struct TestProvider(ImageData);

impl Provider for TestProvider {
    fn get(&self, _opts: &Options) -> Result<(ImageData, HeaderMap)> {
        Ok((self.0.clone(), HeaderMap::new()))
    }
}

pub fn testdata(path: &str) -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "testdata", path]
        .iter()
        .collect()
}

pub fn read_image(path: &str) -> ImageData {
    let path = testdata(path);
    let data = fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    image_data(data)
}

fn image_data(data: Vec<u8>) -> ImageData {
    let format = detect(&data[..], "", "").unwrap();
    ImageData::from_bytes_with_format(format, data)
}

/// Processes `image` with the configuration of the Go `servertest.Suite`.
pub fn process_image(setup: &Setup, options: &str, image: &str) -> Result<ProcessingResult> {
    imgproxy_vips::init_for_tests();

    let env = Env::default();

    let parser_config = parser::Config {
        allow_security_options: true,
        ..Default::default()
    };
    let separator = if options.is_empty() { "" } else { "/" };
    let (o, url) = Parser::new(parser_config, &env)?.parse_path(
        &format!("/{options}{separator}plain/local:///{image}"),
        None,
    )?;

    let security_config = security::Config {
        max_src_resolution: 50_000_000,
        max_src_file_size: 10 * 1024 * 1024,
        max_animation_frames: 100,
        max_animation_frame_resolution: 10 * 1024 * 1024,
        ..Default::default()
    };
    let checker = Arc::new(Checker::new(security_config, &env)?);

    let watermark = setup
        .watermark
        .map(|path| Arc::new(TestProvider(read_image(path))) as Arc<dyn Provider>);

    Processor::new(setup.processing.clone(), checker, watermark)?.process_image(
        &Context::background(),
        &read_image(url.strip_prefix("local:///").unwrap()),
        &o,
    )
}

/// Go `processImageAndCheck`.
pub fn process_image_and_check(setup: &Setup, case: &Case) {
    if let Err(err) = check(setup, case) {
        panic!("{}: {err}", case.name);
    }
}

/// Checks every case and reports all the failures at once: a Go suite runs
/// every case as a subtest of its own.
pub fn check_all(cases: impl IntoIterator<Item = (Setup, Case)>) {
    let mut total = 0;
    let mut failures = Vec::new();

    for (setup, case) in cases {
        total += 1;
        if let Err(err) = check(&setup, &case) {
            failures.push(format!("{}: {err}", case.name));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {total} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn check(setup: &Setup, case: &Case) -> Result<(), String> {
    let result = process_image(setup, &case.options, &case.image).map_err(|err| err.to_string())?;

    let first_page = load(&result.out_data, 1);

    let size = (first_page.width(), first_page.height());
    if size != case.size {
        return Err(format!("size is {size:?}, expected {:?}", case.size));
    }

    let interpretation = first_page.interpretation();
    if let Some(expected) = case.interpretation
        && interpretation != expected
    {
        return Err(format!(
            "interpretation is {interpretation:?}, expected {expected:?}"
        ));
    }

    compare(&result.out_data, &read_reference(case, &result.out_data))
}

fn read_reference(case: &Case, out: &ImageData) -> ImageData {
    let file = format!(
        "go-reference/{}_test.{}",
        case.name.replace('/', "_"),
        out.format()
    );
    let data = fs::read(testdata(&file)).unwrap_or_else(|err| {
        panic!(
            "no reference image {file}: {err}; \
             crates/processing/testdata/gen-go-reference.sh makes them"
        )
    });
    image_data(data)
}

fn load(data: &ImageData, pages: i64) -> Image {
    let mut img = Image::new();
    img.load(data.reader(), data.format(), 1.0, 0, pages)
        .unwrap();
    img
}

/// Requires identical pixels. Go first converts them to 8-bit RGBA and looks at
/// the first frame only (`testutil/image_hash.go`); this compares the decoded
/// pixels as they are, with all their bits, and all the frames.
fn compare(actual: &ImageData, expected: &ImageData) -> Result<(), String> {
    let decode = |data: &ImageData| {
        let pages = if data.format().supports_animation_load() {
            -1
        } else {
            1
        };
        let img = load(data, pages);
        let shape = (
            img.width(),
            img.height(),
            img.page_height(),
            img.bands(),
            img.interpretation(),
        );
        (shape, img.write_to_memory().unwrap())
    };

    let (actual_shape, actual) = decode(actual);
    let (expected_shape, expected) = decode(expected);

    if actual_shape != expected_shape {
        return Err(format!(
            "the image is {actual_shape:?}, in Go it is {expected_shape:?}"
        ));
    }
    if actual.len() != expected.len() {
        return Err(format!(
            "{} bytes of pixels, in Go {}",
            actual.len(),
            expected.len()
        ));
    }

    let differences = || {
        actual
            .iter()
            .zip(&expected)
            .map(|(a, b)| a.abs_diff(*b))
            .enumerate()
            .filter(|(_, diff)| *diff != 0)
    };

    match differences().next() {
        None => Ok(()),
        Some((first, _)) => Err(format!(
            "{} of {} bytes of pixels differ from Go, first at {first}, by up to {}",
            differences().count(),
            actual.len(),
            differences().map(|(_, diff)| diff).max().unwrap(),
        )),
    }
}
