//! The tests of `svg_test.go`, without its benchmark.

use std::io::Read;
use std::thread;

use imgproxy_env::Env;
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::Type;
use imgproxy_options::Options;
use imgproxy_processing_svg::{Config, Processor, SanitizeError};

fn svg(data: impl Into<Vec<u8>>) -> ImageData {
    ImageData::from_bytes_with_format(Type::Svg, data.into())
}

fn read(data: &ImageData) -> Vec<u8> {
    let mut out = Vec::new();
    data.reader().read_to_end(&mut out).unwrap();
    out
}

fn process(data: impl Into<Vec<u8>>) -> ImageData {
    Processor::new(Config::default())
        .process(&Options::new(), &svg(data))
        .unwrap()
}

fn sanitize(data: &str) -> String {
    String::from_utf8(read(&process(data))).unwrap()
}

fn assert_sanitized(tests: &[(&str, &str, &str)]) {
    for (name, input, expected) in tests {
        assert_eq!(sanitize(input), *expected, "{name}");
    }
}

#[test]
fn sanitize_file() {
    let out = process(include_bytes!("../testdata/test1.svg"));

    assert_eq!(out.format(), Type::Svg);
    assert_eq!(
        read(&out).trim_ascii(),
        include_bytes!("../testdata/test1.sanitized.svg").trim_ascii()
    );
}

#[test]
fn sanitize_animation() {
    assert_sanitized(&[
        (
            "animate href",
            r##"<svg><a href="#"><animate attributeName="href" to="javascript:alert(1)"/><text>x</text></a></svg>"##,
            r##"<svg><a href="#"><text>x</text></a></svg>"##,
        ),
        (
            "set xlink:href",
            r##"<svg><a href="#"><set attributeName="xlink:href" to="javascript:alert(1)"/></a></svg>"##,
            r##"<svg><a href="#"/></svg>"##,
        ),
        (
            "uppercase with spaces",
            r##"<svg><a href="#"><animate attributeName=" HREF " to="x"/></a></svg>"##,
            r##"<svg><a href="#"/></svg>"##,
        ),
        (
            "src",
            r#"<svg><image><set attributeName="Src" to="x"/></image></svg>"#,
            r#"<svg><image/></svg>"#,
        ),
        (
            "hex char ref",
            r##"<svg><a href="#"><animate attributeName="&#x68;ref" to="javascript:alert(1)"/></a></svg>"##,
            r##"<svg><a href="#"/></svg>"##,
        ),
        (
            "decimal char ref",
            r##"<svg><a href="#"><animate attributeName="&#104;ref" to="javascript:alert(1)"/></a></svg>"##,
            r##"<svg><a href="#"/></svg>"##,
        ),
        (
            "char ref in namespaced name",
            r##"<svg><a href="#"><animate attributeName="xlink:&#x68;ref" to="javascript:alert(1)"/></a></svg>"##,
            r##"<svg><a href="#"/></svg>"##,
        ),
        (
            "set with uppercase char ref",
            r##"<svg><a href="#"><set attributeName="&#x48;REF" to="javascript:alert(1)"/></a></svg>"##,
            r##"<svg><a href="#"/></svg>"##,
        ),
        (
            "animate onclick",
            r#"<svg><rect><animate attributeName="onclick" to="alert(1)"/></rect></svg>"#,
            r#"<svg><rect/></svg>"#,
        ),
        (
            "set onload",
            r#"<svg><rect><set attributeName="onload" to="alert(1)"/></rect></svg>"#,
            r#"<svg><rect/></svg>"#,
        ),
        (
            "event attr with char ref",
            r#"<svg><rect><animate attributeName="&#111;nclick" to="alert(1)"/></rect></svg>"#,
            r#"<svg><rect/></svg>"#,
        ),
        (
            "event attr with uppercase char ref",
            r#"<svg><rect><set attributeName="&#x4F;NCLICK" to="alert(1)"/></rect></svg>"#,
            r#"<svg><rect/></svg>"#,
        ),
        (
            "event attr with prefix",
            r#"<svg><rect><animate attributeName="xlink:onclick" to="alert(1)"/></rect></svg>"#,
            r#"<svg><rect/></svg>"#,
        ),
        (
            "other attribute kept",
            r#"<svg><rect><animate attributeName="opacity" to="0"/></rect></svg>"#,
            r#"<svg><rect><animate attributeName="opacity" to="0"/></rect></svg>"#,
        ),
    ]);
}

#[test]
fn sanitize_event_attrs() {
    assert_sanitized(&[
        (
            "onclick",
            r#"<svg><rect onclick="alert(1)" fill="red"/></svg>"#,
            r#"<svg><rect fill="red"/></svg>"#,
        ),
        (
            "mixed case",
            r#"<svg><rect OnClIcK="a()" ONLOAD="b()" fill="red"/></svg>"#,
            r#"<svg><rect fill="red"/></svg>"#,
        ),
        (
            "namespaced",
            r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><rect xlink:onfoo="a()" fill="red"/></svg>"#,
            r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><rect fill="red"/></svg>"#,
        ),
        (
            "unlisted event",
            r#"<svg><rect onfuturething="a()" fill="red"/></svg>"#,
            r#"<svg><rect fill="red"/></svg>"#,
        ),
    ]);
}

#[test]
fn sanitize_href() {
    assert_sanitized(&[
        (
            "tab entity in scheme",
            r#"<svg><a href="java&#9;script:alert(1)"><text>x</text></a></svg>"#,
            r#"<svg><a><text>x</text></a></svg>"#,
        ),
        (
            "DOCTYPE entity expanding to javascript",
            r#"<!DOCTYPE svg [<!ENTITY j "javascript:alert(1)">]><svg><a href="&j;"><text>x</text></a></svg>"#,
            r#"<svg><a><text>x</text></a></svg>"#,
        ),
        (
            "DOCTYPE entity with the reported payload",
            r#"<!DOCTYPE svg [<!ENTITY x "javascript:console.log('PWNED_DTD_REALIMGPROXY');void(0)">]><svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><a href="&x;"><text x="10" y="50">click dtd</text></a></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><a><text x="10" y="50">click dtd</text></a></svg>"#,
        ),
        (
            "DOCTYPE entity in xlink:href",
            r#"<!DOCTYPE svg [<!ENTITY j "javascript:alert(1)">]><svg xmlns:xlink="http://www.w3.org/1999/xlink"><a xlink:href="&j;"><text>x</text></a></svg>"#,
            r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><a><text>x</text></a></svg>"#,
        ),
        (
            "use",
            r##"<svg><use href="#a"/><use href="b.svg#a"/><use xlink:href="data:x"/></svg>"##,
            r##"<svg><use href="#a"/><use/><use/></svg>"##,
        ),
        (
            "image",
            r#"<svg><image href="data:image/png;base64,AA"/><image href="javascript:a"/></svg>"#,
            r#"<svg><image href="data:image/png;base64,AA"/><image/></svg>"#,
        ),
    ]);
}

#[test]
fn sanitize_elements() {
    assert_sanitized(&[(
        "at any depth, with their content",
        r#"<svg><g><script>a()</script><g><x:form><rect/></x:form><iframe/><rect/></g></g></svg>"#,
        r#"<svg><g><g><rect/></g></g></svg>"#,
    )]);
}

/// A nested reference must not be expanded recursively.
#[test]
fn sanitize_nested_entities() {
    let out = sanitize(
        r#"<!DOCTYPE svg [<!ENTITY a "javascript:"><!ENTITY b "&a;alert(1)">]><svg><a href="&b;"><text>x</text></a></svg>"#,
    );

    assert!(!out.contains("javascript:"), "{out}");
    assert!(!out.contains("DOCTYPE"), "{out}");
}

#[test]
fn sanitize_billion_laughs() {
    let mut input = r#"<!DOCTYPE svg [<!ENTITY lol "lol">"#.to_owned();
    let mut prev = "lol".to_owned();
    for i in 1..=8 {
        let value = format!("&{prev};").repeat(10);
        prev = format!("lol{i}");
        input += &format!(r#"<!ENTITY {prev} "{value}">"#);
    }
    input += &format!("]><svg><text>&{prev};</text></svg>");

    assert!(process(input).size().unwrap() < 4 << 10);
}

/// Go recurses over the elements, which its growable stacks allow.
#[test]
fn deeply_nested_document() {
    const DEPTH: usize = 200_000;

    let nested = |attrs: &str| {
        format!(
            "<svg>{}<rect/>{}</svg>",
            format!("<g{attrs}>").repeat(DEPTH),
            "</g>".repeat(DEPTH)
        )
    };
    let input = format!(
        r#"<!DOCTYPE svg [<!ENTITY a "b">]>{}"#,
        nested(r#" onclick="a()""#)
    );
    let expected = nested("");

    let out = thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || sanitize(&input))
        .unwrap()
        .join()
        .unwrap();
    assert!(out == expected);
}

#[test]
fn malformed_document() {
    let err = Processor::new(Config::default())
        .process(&Options::new(), &svg("<svg><g></svg>"))
        .unwrap_err();

    assert!(err.is::<SanitizeError>());
    assert_eq!(err.status_code(), 422);
    assert_eq!(err.public_message(), "Broken or unsupported SVG image");
    assert!(err.should_report());
}

#[test]
fn other_data_is_not_changed() {
    const DATA: &str = "<svg><script/></svg>";

    let jpeg = ImageData::from_bytes_with_format(Type::Jpeg, DATA);
    let processor = Processor::new(Config::default());
    let out = processor.process(&Options::new(), &jpeg).unwrap();
    assert_eq!(out.format(), Type::Jpeg);
    assert_eq!(read(&out), DATA.as_bytes());

    let env = Env::from_pairs([("IMGPROXY_SANITIZE_SVG", "false")]);
    let config = Config::load_from_env(&env).unwrap();
    config.validate(&env).unwrap();
    let out = Processor::new(config)
        .process(&Options::new(), &svg(DATA))
        .unwrap();
    assert_eq!(read(&out), DATA.as_bytes());
}
