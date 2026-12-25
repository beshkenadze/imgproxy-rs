use std::collections::HashMap;
use std::fmt::Debug;
use std::io::Write;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Desc, Env};
use imgproxy_imagetype::Type;
use time::{Duration, OffsetDateTime};

const VAR: &str = "TEST_ENV_VAR";

fn parse<V: Default>(desc: Desc<V>, input: &str) -> Result<V> {
    let mut result = V::default();
    desc.parse(&Env::from_pairs([(VAR, input)]), &mut result)?;
    Ok(result)
}

#[track_caller]
fn check<V: Default + PartialEq + Debug>(desc: Desc<V>, input: &str, want: V) {
    assert_eq!(parse(desc, input).unwrap(), want, "{input:?}");
}

#[track_caller]
fn check_err<V: Default + Debug>(desc: Desc<V>, input: &str, want: &str) {
    let err = parse(desc, input).unwrap_err().to_string();
    assert!(err.contains(want), "{input:?}: {err}");
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn string() {
    check(env::string(VAR), "hello world", "hello world".to_owned());
    check(env::string(VAR), " padded ", " padded ".to_owned());
}

#[test]
fn bool() {
    for (input, want) in [("true", true), ("false", false), ("1", true), ("0", false)] {
        check(env::bool(VAR), input, want);
    }
    for input in ["invalid", "yes", "tRUE", " true"] {
        check_err(
            env::bool(VAR),
            input,
            &format!("strconv.ParseBool: parsing \"{input}\": invalid syntax"),
        );
    }
}

#[test]
fn float() {
    for (input, want) in [
        ("3.25", 3.25),
        ("42", 42.0),
        ("5.", 5.0),
        ("+.5", 0.5),
        ("1_000.5", 1000.5),
        ("-Inf", f64::NEG_INFINITY),
    ] {
        check(env::float(VAR), input, want);
    }
    for input in ["not-a-number", "+nan", "1e", " 1", "1__0", "_1", "1_"] {
        check_err(
            env::float(VAR),
            input,
            &format!("strconv.ParseFloat: parsing \"{input}\": invalid syntax"),
        );
    }
    check_err(
        env::float(VAR),
        "1e400",
        "strconv.ParseFloat: parsing \"1e400\": value out of range",
    );
}

#[test]
fn int() {
    for (input, want) in [
        ("42", 42),
        ("-1", -1),
        ("+5", 5),
        ("-9223372036854775808", i64::MIN),
    ] {
        check(env::int(VAR), input, want);
    }
    for input in ["not-a-number", "-", "++5", "-+5", "1_0", " 1", "1.5"] {
        check_err(
            env::int(VAR),
            input,
            &format!("strconv.Atoi: parsing \"{input}\": invalid syntax"),
        );
    }
    for input in ["9223372036854775808", "-99999999999999999999"] {
        check_err(
            env::int(VAR),
            input,
            &format!("strconv.Atoi: parsing \"{input}\": value out of range"),
        );
    }
}

#[test]
fn mega_int() {
    for (input, want) in [("1.5", 1_500_000), ("2", 2_000_000), ("0.5", 500_000)] {
        check(env::mega_int(VAR), input, want);
    }
    check_err(env::mega_int(VAR), "invalid", "strconv.ParseFloat");
}

#[test]
fn duration() {
    check(env::duration(VAR), "30", Duration::seconds(30));
    check(env::duration(VAR), "-1", Duration::seconds(-1));
    check_err(env::duration(VAR), "not-a-number", "strconv.Atoi");
}

#[test]
fn duration_millis() {
    check(
        env::duration_millis(VAR),
        "500",
        Duration::milliseconds(500),
    );
    check_err(env::duration_millis(VAR), "not-a-number", "strconv.Atoi");
}

static SIZES: [(&str, i64); 3] = [("small", 1), ("medium", 2), ("large", 3)];

#[test]
fn enum_() {
    static DESC: env::Enum<i64> = env::enum_(VAR, &SIZES);

    for (input, want) in [("small", 1), ("LARGE", 3), ("MeDiUm", 2)] {
        check(DESC, input, want);
    }
    check_err(
        DESC,
        "Invalid",
        "(format: small|medium|large): parse error: invalid value \"invalid\",",
    );
}

#[test]
fn enum_name() {
    assert_eq!(env::enum_name(&SIZES, &2, "?"), "medium");
    assert_eq!(env::enum_name(&SIZES, &9, "?"), "?");
}

#[test]
fn string_slice() {
    for (input, want) in [
        ("one,two,three", strings(&["one", "two", "three"])),
        (" one , two , three ", strings(&["one", "two", "three"])),
        ("single", strings(&["single"])),
        ("a,,b", strings(&["a", "", "b"])),
        ("", vec![]),
    ] {
        check(env::string_slice(VAR), input, want);
    }
}

#[test]
fn string_slice_sep() {
    static SEP: env::String = env::string("TEST_SEP_VAR");
    static DESC: env::StringSlice = env::string_slice_sep(VAR, &SEP);

    for (sep, input, want) in [
        ("|", "one|two|three", strings(&["one", "two", "three"])),
        ("", "one,two,three", strings(&["one", "two", "three"])),
        (
            ";",
            " one ; two ; three ",
            strings(&["one", "two", "three"]),
        ),
        ("", "", vec![]),
    ] {
        let mut result = Vec::new();
        DESC.parse(
            &Env::from_pairs([("TEST_SEP_VAR", sep), (VAR, input)]),
            &mut result,
        )
        .unwrap();
        assert_eq!(result, want);
    }
    check(DESC, "a,b", strings(&["a", "b"]));
}

#[test]
fn url_path() {
    for (input, want) in [
        ("path/to/resource", "/path/to/resource"),
        ("/path/to/resource/", "/path/to/resource"),
        ("/path?query=value", "/path"),
        ("/path#fragment", "/path"),
        (
            "path/to/resource/?query=value#fragment",
            "/path/to/resource",
        ),
        ("/", ""),
        ("", ""),
    ] {
        check(env::url_path(VAR), input, want.to_owned());
    }
}

#[test]
fn image_types() {
    let want = vec![Type::Jpeg, Type::Png, Type::Webp];
    check(env::image_types(VAR), "jpg,png,webp", want.clone());
    check(env::image_types(VAR), " jpg , png , webp ", want);
    check(env::image_types(VAR), "", vec![]);
    check_err(
        env::image_types(VAR),
        "jpg,unknown,png",
        "unknown image format: unknown",
    );
}

#[test]
fn image_types_quality() {
    let desc = env::image_types_quality(VAR);

    check(
        desc,
        "jpg=80,png=90,webp=85",
        HashMap::from([(Type::Jpeg, 80), (Type::Png, 90), (Type::Webp, 85)]),
    );
    check(
        desc,
        " jpg = 80 , png = 90 ",
        HashMap::from([(Type::Jpeg, 80), (Type::Png, 90)]),
    );
    check(desc, "", HashMap::new());

    for (input, want) in [
        ("jpg80", "invalid format quality string: jpg80"),
        ("jpg=", "missing quality for format: jpg"),
        ("=80", "missing image format in: =80"),
        ("jpg=invalid", "invalid quality: invalid"),
        ("jpg=150", "invalid quality: 150"),
        ("jpg=0", "invalid quality: 0"),
        ("unknown=80", "unknown image format: unknown"),
    ] {
        check_err(desc, input, want);
    }
}

#[test]
fn url_patterns() {
    let desc = env::url_patterns(VAR);

    assert_eq!(parse(desc, "").unwrap().len(), 0);
    assert_eq!(parse(desc, "*.jpg,*.png").unwrap().len(), 2);

    let images = parse(desc, "image*.jpg").unwrap();
    assert!(images[0].is_match("image123.jpg"));
    assert!(!images[0].is_match("photo.jpg"));

    let nested = parse(desc, "images/*/photo.jpg").unwrap();
    assert!(nested[0].is_match("images/vacation/photo.jpg"));
    assert!(!nested[0].is_match("images/a/b/photo.jpg"));
}

#[test]
fn hex_slice() {
    let desc = env::hex_slice(VAR);
    let want = vec![b"Hello".to_vec(), b"World".to_vec()];

    check(desc, "48656c6c6f,576f726c64", want.clone());
    check(desc, " 48656c6C6f , 576f726c64 ", want);
    check(desc, "", vec![]);
    check_err(
        desc,
        "not-hex",
        "not-hex expected to be hex-encoded string: encoding/hex: invalid byte: U+006E 'n'",
    );
    check_err(desc, "abc", "encoding/hex: odd length hex string");
    check_err(desc, "é", "encoding/hex: invalid byte: U+00C3 'Ã'");
}

#[test]
fn string_map() {
    let desc = env::string_map(VAR);
    let want = HashMap::from([
        ("key1".to_owned(), "value1".to_owned()),
        ("key2".to_owned(), "value2".to_owned()),
    ]);

    for input in [
        "key1=value1;key2=value2",
        " key1=value1 ; key2=value2 ",
        "key1=value1;;key2=value2",
    ] {
        check(desc, input, want.clone());
    }
    check(desc, "", HashMap::new());
    check_err(desc, "invalidentry", "invalid key/value: invalidentry");
}

#[test]
fn url_replacements() {
    let desc = env::url_replacements(VAR);

    let result = parse(desc, "mys3://=s3://my_bucket/;http://*.x/=y=z").unwrap();
    assert_eq!(result.len(), 2);
    assert!(result[0].regexp.is_match("mys3://image.jpg"));
    assert_eq!(result[0].replacement, "s3://my_bucket/");
    assert_eq!(result[1].replacement, "y=z");

    assert!(parse(desc, "").unwrap().is_empty());
    check_err(desc, "a=b;", "invalid key/value: ");
}

#[test]
fn string_slice_file() {
    let desc = env::string_slice_file(VAR);
    let want = strings(&["line1", "line2", "line3"]);

    for content in [
        "line1\nline2\nline3\n",
        "line1\n\nline2\n\n\nline3\n",
        "line1\n# comment\nline2\n# another comment\nline3\n",
        "  line1  \n  line2\nline3  \n",
        "line1\nline2\nline3",
    ] {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        check(desc, file.path().to_str().unwrap(), want.clone());
    }

    check(desc, "", vec![]);
    check_err(
        desc,
        "/nonexistent/file.txt",
        "can't read file /nonexistent/file.txt: \
         open /nonexistent/file.txt: no such file or directory",
    );
}

#[test]
fn date_time() {
    let desc = env::date_time(VAR);

    check(desc, "", None);
    for (input, unix) in [
        ("2006-01-02T15:04:05Z", 1_136_214_245),
        ("2006-01-02T15:04:05+01:00", 1_136_210_645),
    ] {
        let want = OffsetDateTime::from_unix_timestamp(unix).unwrap();
        check(desc, input, Some(want));
    }
    check_err(desc, "invalid-date", "parsing time \"invalid-date\"");
}

#[test]
fn regexp_from_pattern() {
    for (pattern, should_match, shouldnt_match) in [
        ("test.jpg", vec!["test.jpg"], "test2.jpg"),
        ("*.jpg", vec!["image.jpg", "photo123.jpg"], "dir/image.jpg"),
        ("*-*-*.jpg", vec!["img-01-thumb.jpg"], "img-01.jpg"),
        ("prefix*", vec!["prefix123"], "notprefix"),
    ] {
        let re = env::regexp_from_pattern(pattern);
        for s in should_match {
            assert!(re.is_match(s), "{pattern} {s}");
        }
        assert!(!re.is_match(shouldnt_match), "{pattern}");
    }
}

#[test]
fn existing_file_path() {
    let desc = env::existing_file_path(VAR);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test1.jpg");
    std::fs::write(&file, "").unwrap();
    let file = file.to_str().unwrap();
    let missing = format!("{file}.missing");

    check(desc, "", String::new());
    check(desc, file, file.to_owned());
    check_err(
        desc,
        &missing,
        &format!("cannot access file {missing}: stat {missing}: no such file or directory"),
    );

    let dir = dir.path().to_str().unwrap();
    check_err(desc, dir, &format!("{dir} is a directory, expected a file"));
}
