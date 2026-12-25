//! Compares the parser with the results of the Go one. The files in `testdata`
//! were written by the Go code, see the comments of the tests.

use std::time::UNIX_EPOCH;

use imgproxy_base::errctx::Error;
use imgproxy_clientfeatures::Features;
use imgproxy_env::Env;
use imgproxy_options::{Options, Repr};
use serde_json::{Value, json};

use crate::errors::*;
use crate::url::{decode_base64, path_unescape};
use crate::{Config, Parser, strconv};

fn lines(data: &str) -> impl Iterator<Item = Value> {
    data.lines().map(|line| serde_json::from_str(line).unwrap())
}

fn hex(data: Vec<u8>) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every line is the input, then the result of `ParseFloat` (its bits),
/// `Atoi`, `ParseUint(s, 10, 8)`, `ParseBool`, `RawURLEncoding.DecodeString`
/// after the padding is cut, and `PathUnescape`; `null` is an error.
#[test]
fn std_functions_match_go() {
    for case in lines(include_str!("../../testdata/go_std.jsonl")) {
        let s = case[0].as_str().unwrap();

        // Go and Rust use different payloads for a NaN.
        let float = strconv::parse_float(s).map(|f| {
            if f.is_nan() {
                "NaN".to_owned()
            } else {
                format!("{:016x}", f.to_bits())
            }
        });
        let got = json!([
            s,
            float,
            strconv::parse_int(s),
            strconv::parse_uint8(s),
            strconv::parse_bool(s),
            decode_base64(s).map(hex),
            path_unescape(s).map(hex),
        ]);

        assert_eq!(got, case);
    }
}

fn dump_options(o: &Options) -> Value {
    o.map()
        .iter()
        .map(|(key, value)| {
            let value = match value.repr() {
                Repr::Bool(v) => format!("bool {v}"),
                Repr::Int(v) => format!("int {v}"),
                Repr::Float(v) if v.is_nan() => "float NaN".to_owned(),
                Repr::Float(v) => format!("float {:016x}", v.to_bits()),
                Repr::Str(v) => format!("string {v}"),
                Repr::Time(t) => {
                    let secs = match t.duration_since(UNIX_EPOCH) {
                        Ok(d) => i128::from(d.as_secs()),
                        Err(e) => -i128::from(e.duration().as_secs()),
                    };
                    format!("time {secs}")
                }
                Repr::Other(v) => format!("other {v}"),
            };
            (key.clone(), json!(value))
        })
        .collect()
}

fn error_type(err: &Error) -> &'static str {
    if err.is::<InvalidUrlError>() {
        "InvalidURLError"
    } else if err.is::<UnknownOptionError>() {
        "UnknownOptionError"
    } else if err.is::<ForbiddenOptionError>() {
        "ForbiddenOptionError"
    } else if err.is::<OptionArgumentError>() {
        "OptionArgumentError"
    } else if err.is::<SecurityOptionsError>() {
        "SecurityOptionsError"
    } else {
        "other"
    }
}

/// Every line has the `env` of the config, the `path`, the `features` and the
/// result of `ParsePath`: the `url` with the options or the error. The Go code
/// that wrote it was changed in one place: the names of the resizing types in
/// the error come in the order of the table, not in the random map order.
#[test]
fn parse_path_matches_go() {
    for case in lines(include_str!("../../testdata/go_paths.jsonl")) {
        let vars = case["env"].as_object().unwrap();
        let env = Env::from_pairs(vars.iter().map(|(k, v)| (k, v.as_str().unwrap())));
        let parser = Parser::new(Config::load_from_env(&env).unwrap(), &env).unwrap();

        let features = case["features"].as_object().map(|f| Features {
            prefer_webp: f["PreferWebP"] == true,
            enforce_webp: f["EnforceWebP"] == true,
            prefer_avif: f["PreferAvif"] == true,
            enforce_avif: f["EnforceAvif"] == true,
            prefer_jxl: f["PreferJxl"] == true,
            enforce_jxl: f["EnforceJxl"] == true,
            client_hints_width: f["ClientHintsWidth"].as_i64().unwrap(),
            client_hints_dpr: f["ClientHintsDPR"].as_f64().unwrap(),
        });

        let path = case["path"].as_str().unwrap();
        let got = match parser.parse_path(path, features.as_ref()) {
            Ok((o, url)) => json!({"url": url, "options": dump_options(&o)}),
            Err(err) => json!({
                "type": error_type(&err),
                "message": err.to_string(),
                "public_message": err.public_message(),
                "status": err.status_code(),
                "docs_url": err.docs_url(),
                "report": err.should_report(),
            }),
        };

        assert_eq!(got, case["result"], "{path} with {vars:?}");
    }
}
