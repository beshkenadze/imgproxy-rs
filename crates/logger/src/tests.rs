//! The Go `formatter_*_test.go` and `config_test.go`, and a comparison with
//! the output of the Go handler (`testdata/golden_*.txt`).

// 3.14 is the value that the Go tests log.
#![allow(clippy::approx_constant)]

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use jiff::ZonedDateTime;
use jiff::civil::date;
use jiff::tz::TimeZone;

use crate::test_util::{SharedBuf, strip_time};
use crate::text::format_rfc3339;
use crate::{Attr, Config, Format, Handler, Hook, Level, Record, Value, process_groups};

const LEVELS: [Level; 5] = [
    Level::Debug,
    Level::Info,
    Level::Warn,
    Level::Error,
    Level::Critical,
];
const FORMATS: [Format; 4] = [
    Format::Structured,
    Format::Pretty,
    Format::Json,
    Format::Gcp,
];

fn a(key: &'static str, value: impl Into<Value>) -> Attr {
    Attr::new(key, value)
}

fn new_handler(level: Level, format: Format) -> (Handler, SharedBuf) {
    let buf = SharedBuf::default();
    (
        Handler::new(
            buf.clone(),
            Config {
                level,
                format,
                ..Config::default()
            },
        ),
        buf,
    )
}

/// Go tests use UTC; here the time is always shown in the local zone.
fn local_time() -> SystemTime {
    date(1984, 1, 2)
        .at(3, 4, 5, 6)
        .to_zoned_datetime(TimeZone::system())
        .unwrap()
        .try_into()
        .unwrap()
}

fn strip_colors(s: &str) -> String {
    let mut parts = s.split('\x1b');
    let mut out = parts.next().unwrap().to_owned();
    for part in parts {
        out.push_str(part.split_once('m').unwrap().1);
    }
    out
}

/// The next record without its timestamp and colors.
fn output(format: Format, buf: &SharedBuf) -> String {
    strip_time(format, &strip_colors(&buf.take()))
}

fn any_struct() -> Value {
    Value::Any {
        text: "{Field1:value Field2:42}".into(),
        json: r#"{"Field1":"value","Field2":42}"#.into(),
    }
}

fn check_levels(format: Format, line: impl Fn(Level) -> &'static str) {
    for (i, min) in LEVELS.into_iter().enumerate() {
        let (handler, buf) = new_handler(min, format);

        let mut lines = Vec::new();
        for level in LEVELS {
            handler.log(level, "Some message", vec![]);
            let out = buf.take();
            if !out.is_empty() {
                lines.push(strip_time(format, &strip_colors(&out)));
            }
        }

        let expected: Vec<&str> = LEVELS[i..].iter().map(|l| line(*l)).collect();
        assert_eq!(lines, expected);
    }
}

#[test]
fn structured_level() {
    check_levels(Format::Structured, |level| match level {
        Level::Debug => "level=\"DEBUG\" msg=\"Some message\"\n",
        Level::Info => "level=\"INFO\" msg=\"Some message\"\n",
        Level::Warn => "level=\"WARNING\" msg=\"Some message\"\n",
        Level::Error => "level=\"ERROR\" msg=\"Some message\"\n",
        Level::Critical => "level=\"CRITICAL\" msg=\"Some message\"\n",
    });
}

#[test]
fn pretty_level() {
    check_levels(Format::Pretty, |level| match level {
        Level::Debug => "[DBG] Some message\n",
        Level::Info => "[INF] Some message\n",
        Level::Warn => "[WRN] Some message\n",
        Level::Error => "[ERR] Some message\n",
        Level::Critical => "[CRT] Some message\n",
    });
}

#[test]
fn json_level() {
    check_levels(Format::Json, |level| match level {
        Level::Debug => "\"level\":\"DEBUG\",\"msg\":\"Some message\"}\n",
        Level::Info => "\"level\":\"INFO\",\"msg\":\"Some message\"}\n",
        Level::Warn => "\"level\":\"WARNING\",\"msg\":\"Some message\"}\n",
        Level::Error => "\"level\":\"ERROR\",\"msg\":\"Some message\"}\n",
        Level::Critical => "\"level\":\"CRITICAL\",\"msg\":\"Some message\"}\n",
    });
}

#[test]
fn timestamp_is_the_record_time() {
    let record = Record {
        time: local_time(),
        level: Level::Info,
        message: "m".into(),
        attrs: vec![],
    };
    let rfc3339 = format_rfc3339(local_time());

    for (format, expected) in [
        (
            Format::Structured,
            "time=\"1984-01-02 03:04:05\" level=\"INFO\" msg=\"m\"\n".to_owned(),
        ),
        (
            Format::Pretty,
            "1984-01-02 03:04:05 \x1b[1;32m[INF]\x1b[0m m\n".to_owned(),
        ),
        (
            Format::Json,
            format!("{{\"time\":\"{rfc3339}\",\"level\":\"INFO\",\"msg\":\"m\"}}\n"),
        ),
        (
            Format::Gcp,
            format!("{{\"time\":\"{rfc3339}\",\"severity\":\"INFO\",\"message\":\"m\"}}\n"),
        ),
    ] {
        let (handler, buf) = new_handler(Level::Info, format);
        handler.handle(&record).unwrap();
        assert_eq!(buf.take(), expected);
    }
}

fn check_info(format: Format, attrs: Vec<Attr>, expected: &str) {
    let (handler, buf) = new_handler(Level::Info, format);
    handler.log(Level::Info, "Test message", attrs);
    assert_eq!(output(format, &buf), expected);
}

fn test_attributes() -> Vec<Attr> {
    vec![
        a("string", "value"),
        a("int", -100_i64),
        a("uint64", 200_u64),
        a("float64", 3.14_f64),
        a("bool", true),
        a("timearg", local_time()),
        a("duration", Duration::from_secs(60)),
        a("err", Value::Error("error value".into())),
        a("any", any_struct()),
    ]
}

#[test]
fn structured_attributes() {
    check_info(
        Format::Structured,
        test_attributes(),
        concat!(
            r#"level="INFO" msg="Test message" string="value" int=-100 uint64=200 float64=3.14 "#,
            r#"bool=true timearg="1984-01-02 03:04:05" duration="1m0s" err="error value" "#,
            r#"any="{Field1:value Field2:42}""#,
            "\n"
        ),
    );
}

#[test]
fn pretty_attributes() {
    check_info(
        Format::Pretty,
        test_attributes(),
        concat!(
            r#"[INF] Test message string=value int=-100 uint64=200 float64=3.14 "#,
            r#"bool=true timearg="1984-01-02 03:04:05" duration=1m0s err="error value" "#,
            r#"any="{Field1:value Field2:42}""#,
            "\n"
        ),
    );
}

#[test]
fn json_attributes() {
    check_info(
        Format::Json,
        test_attributes(),
        &format!(
            concat!(
                r#""level":"INFO","msg":"Test message","string":"value","int":-100,"#,
                r#""uint64":200,"float64":3.14,"bool":true,"timearg":"{}","#,
                r#""duration":60000000000,"err":"error value","#,
                r#""any":{{"Field1":"value","Field2":42}}}}"#,
                "\n"
            ),
            format_rfc3339(local_time())
        ),
    );
}

/// The handler of the Go `TestGroups`, up to `group2`.
fn grouped(handler: &Handler) -> Handler {
    handler
        .with_attrs(vec![a("string", "value"), a("int", -100_i64)])
        .with_group("group1")
        .with_attrs(vec![a("uint64", 200_u64), a("float64", 3.14_f64)])
        .with_group("group2")
        .with_attrs(vec![a(
            "group3",
            vec![a("bool", true), a("timearg", local_time())],
        )])
        .with_attrs(vec![a("empty_group", vec![])])
        .with_group("group4")
}

fn check_groups(format: Format, not_empty: &str, empty: &str) {
    let (handler, buf) = new_handler(Level::Info, format);

    grouped(&handler).log(
        Level::Info,
        "Test message",
        vec![
            a("duration", Duration::from_secs(60)),
            a("any", any_struct()),
        ],
    );
    assert_eq!(output(format, &buf), not_empty);

    grouped(&handler)
        .with_group("group5")
        .log(Level::Info, "Test message", vec![]);
    assert_eq!(output(format, &buf), empty);
}

#[test]
fn structured_groups() {
    const COMMON: &str = concat!(
        r#"level="INFO" msg="Test message" string="value" int=-100 "#,
        r#"group1.uint64=200 group1.float64=3.14 group1.group2.group3.bool=true "#,
        r#"group1.group2.group3.timearg="1984-01-02 03:04:05""#,
    );
    check_groups(
        Format::Structured,
        &format!(
            "{COMMON} {} {}\n",
            r#"group1.group2.group4.duration="1m0s""#,
            r#"group1.group2.group4.any="{Field1:value Field2:42}""#
        ),
        &format!("{COMMON}\n"),
    );
}

#[test]
fn pretty_groups() {
    const COMMON: &str = concat!(
        "[INF] Test message string=value int=-100 group1={ uint64=200 float64=3.14 ",
        r#"group2={ group3={ bool=true timearg="1984-01-02 03:04:05" }"#,
    );
    check_groups(
        Format::Pretty,
        &format!(
            "{COMMON} {}\n",
            r#"group4={ duration=1m0s any="{Field1:value Field2:42}" } } }"#
        ),
        &format!("{COMMON} }} }}\n"),
    );
}

#[test]
fn json_groups() {
    let common = format!(
        concat!(
            r#""level":"INFO","msg":"Test message","string":"value","int":-100,"#,
            r#""group1":{{"uint64":200,"float64":3.14,"#,
            r#""group2":{{"group3":{{"bool":true,"timearg":"{}"}}"#,
        ),
        format_rfc3339(local_time())
    );
    check_groups(
        Format::Json,
        &format!(
            "{common},{}\n",
            r#""group4":{"duration":60000000000,"any":{"Field1":"value","Field2":42}}}}}"#
        ),
        &format!("{common}}}}}}}\n"),
    );
}

fn quoting_attrs() -> Vec<Attr> {
    vec![
        a("key", "value"),
        a("key with spaces", "value with spaces"),
        a("key\"with\"quotes", "value\"with\"quotes"),
        a("key\nwith\nnewlines", "value\nwith\nnewlines"),
        a("<key>", "<value>"),
        a("group name", vec![a("key", "value")]),
    ]
}

#[test]
fn structured_quoting() {
    check_info(
        Format::Structured,
        quoting_attrs(),
        concat!(
            r#"level="INFO" msg="Test message" key="value" "#,
            r#""key with spaces"="value with spaces" "#,
            r#""key\"with\"quotes"="value\"with\"quotes" "#,
            r#""key\nwith\nnewlines"="value\nwith\nnewlines" "#,
            r#"<key>="<value>" "group name.key"="value""#,
            "\n"
        ),
    );
}

#[test]
fn pretty_quoting() {
    check_info(
        Format::Pretty,
        quoting_attrs(),
        concat!(
            r#"[INF] Test message key=value "#,
            r#""key with spaces"="value with spaces" "#,
            r#""key\"with\"quotes"="value\"with\"quotes" "#,
            r#""key\nwith\nnewlines"="value\nwith\nnewlines" "#,
            r#"<key>=<value> "group name"={ key=value }"#,
            "\n"
        ),
    );
}

#[test]
fn json_escaping() {
    check_info(
        Format::Json,
        quoting_attrs(),
        concat!(
            r#""level":"INFO","msg":"Test message","key":"value","#,
            r#""key with spaces":"value with spaces","#,
            r#""key\"with\"quotes":"value\"with\"quotes","#,
            r#""key\nwith\nnewlines":"value\nwith\nnewlines","#,
            r#""<key>":"<value>","group name":{"key":"value"}}"#,
            "\n"
        ),
    );
}

fn special_attrs() -> Vec<Attr> {
    vec![
        a("stack", "stack value\nwith new lines"),
        a("key1", "value1"),
        a(
            "error",
            &Error::text("test").with_docs_url("http://example.com"),
        ),
        a("key2", "value2"),
        a("source", "source value"),
        a("key3", "value3"),
        a(
            "group",
            vec![
                a("stack", "stack in group"),
                a("error", "error in group"),
                a("source", "source in group"),
            ],
        ),
    ]
}

#[test]
fn structured_special_fields() {
    check_info(
        Format::Structured,
        special_attrs(),
        concat!(
            r#"level="INFO" msg="Test message" key1="value1" key2="value2" key3="value3" "#,
            r#"group.stack="stack in group" group.error="error in group" "#,
            r#"group.source="source in group" "#,
            r#"error="test" error_docs_url="http://example.com" source="source value" "#,
            r#"stack="stack value\nwith new lines""#,
            "\n"
        ),
    );
}

#[test]
fn pretty_special_fields() {
    check_info(
        Format::Pretty,
        special_attrs(),
        concat!(
            r#"[INF] Test message key1=value1 key2=value2 key3=value3 "#,
            r#"group={ stack="stack in group" error="error in group" source="source in group" } "#,
            r#"error=test error_docs_url="http://example.com" source="source value""#,
            "\nstack value\nwith new lines\n"
        ),
    );
}

#[test]
fn json_special_fields() {
    check_info(
        Format::Json,
        special_attrs(),
        concat!(
            r#""level":"INFO","msg":"Test message","#,
            r#""key1":"value1","key2":"value2","key3":"value3","#,
            r#""group":{"stack":"stack in group","error":"error in group","#,
            r#""source":"source in group"},"#,
            r#""error":"test","error_docs_url":"http://example.com","source":"source value","#,
            r#""stack":"stack value\nwith new lines"}"#,
            "\n"
        ),
    );
}

/// Writes the records that the Go program behind `testdata` wrote.
fn log_golden_records(h: &Handler) {
    let info = |msg: &str, attrs| h.log(Level::Info, msg, attrs);
    let error = |msg: &str| a("error", Value::Error(msg.into()));

    info(
        "fl",
        vec![
            a("a", 1e5),
            a("b", 1e6),
            a("c", 1234567.5),
            a("d", 1e20),
            a("e", 1e21),
            a("f", 1e-4),
            a("g", 1e-5),
            a("h", 1.5e-7),
            a("i", -0.0),
            a("j", 1e100),
            a("k", 100000000.0),
            a("l", 5e-324),
        ],
    );
    info(
        "nan",
        vec![
            a("a", f64::NAN),
            a("b", f64::INFINITY),
            a("c", f64::NEG_INFINITY),
        ],
    );
    info(
        "esc \x01\x7f\"\\\x07\x08\x0c\n\r\t\x0b é \u{2028} \u{200b} \u{e0001} \u{1f600} \u{fffd} \u{301} \u{a0}",
        vec![
            a(
                "ké",
                "v é\x01\x7f\"\\\x07\x08\x0c\n\r\t\x0b\u{2028}\u{200b}\u{e0001}\u{1f600}\u{301}\u{a0}<>&",
            ),
            a("empty", ""),
            a("", "emptykey"),
        ],
    );
    info(
        "dur",
        vec![
            a("a", Duration::ZERO),
            a("b", Duration::from_nanos(1)),
            a("c", Duration::from_nanos(1500)),
            a("d", Duration::from_micros(1500)),
            a("e", Duration::from_millis(1500)),
            a("f", Duration::from_secs(90 * 60)),
            a("g", Duration::new(100 * 3600, 1)),
            a("h", Duration::from_nanos(i64::MAX as u64)),
        ],
    );
    info(
        "groups",
        vec![
            a("a", vec![a("b", vec![])]),
            a("", vec![a("x", 1_i64)]),
            a("c", vec![a("", vec![a("y", 2_i64)]), a("z", 3_i64)]),
        ],
    );
    info(
        "special",
        vec![
            a("error", vec![a("a b", "c d"), a("n", 1_i64)]),
            a("source", 5_i64),
            a("stack", 1.5),
        ],
    );
    h.with_attrs(vec![error("boom boom"), a("source", "s")])
        .with_group("g")
        .log(
            Level::Warn,
            "prefixed",
            vec![a("k", 1_i64), a("error", "inner")],
        );
    h.with_attrs(vec![a(
        "error",
        &Error::text("boom").with_docs_url("http://e.com"),
    )])
    .with_group("g")
    .log(Level::Error, "empty group", vec![]);
    h.with_attrs(vec![a("e", vec![])])
        .with_group("g")
        .with_attrs(vec![a("a", 1_i64)])
        .with_group("h")
        .log(Level::Critical, "crit", vec![a("empty", vec![])]);
    info(
        "dup",
        vec![
            a("error", "one"),
            a("error", "two"),
            a("time", "t"),
            a("msg", "m"),
        ],
    );
}

/// Cuts the timestamp from every record: the handler makes one write for each.
struct StripTime(Format, SharedBuf);

impl io::Write for StripTime {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let record = std::str::from_utf8(data).unwrap();
        self.1.write_all(strip_time(self.0, record).as_bytes())?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn output_matches_go() {
    for format in FORMATS {
        let expected = match format {
            Format::Structured => include_str!("../testdata/golden_structured.txt"),
            Format::Pretty => include_str!("../testdata/golden_pretty.txt"),
            Format::Json => include_str!("../testdata/golden_json.txt"),
            Format::Gcp => include_str!("../testdata/golden_gcp.txt"),
        };

        let buf = SharedBuf::default();
        let config = Config {
            level: Level::Debug,
            format,
            ..Config::default()
        };
        log_golden_records(&Handler::new(StripTime(format, buf.clone()), config));

        assert_eq!(buf.take(), expected, "{format:?}");
    }
}

#[derive(Default)]
struct RecordingHook(Mutex<Vec<(Record, Vec<String>, String)>>);

impl Hook for RecordingHook {
    fn enabled(&self, level: Level) -> bool {
        level >= Level::Info
    }

    fn fire(&self, record: &Record, groups: &[Attr], formatted: &[u8]) -> Result<()> {
        let steps = process_groups(groups)
            .map(|g| format!("{:?}+{}", g.name, g.attrs.len()))
            .collect();
        let line = String::from_utf8(formatted.to_vec()).unwrap();
        self.0.lock().unwrap().push((record.clone(), steps, line));
        Err(Error::text("hook failed"))
    }
}

#[test]
fn hooks() {
    let (handler, buf) = new_handler(Level::Error, Format::Structured);
    let hook = Arc::new(RecordingHook::default());
    assert!(!handler.enabled(Level::Info));

    handler.add_hook(hook.clone());
    assert!(handler.enabled(Level::Info));
    assert!(!handler.enabled(Level::Debug));

    let derived = handler.with_attrs(vec![a("k", "v")]).with_group("g");
    derived.log(Level::Debug, "skipped", vec![]);
    derived.log(Level::Info, "hook only", vec![]);
    assert_eq!(buf.take(), "");

    let err = derived
        .handle(&Record::new(Level::Error, "both", vec![]))
        .unwrap_err();
    assert_eq!(err.to_string(), "hook failed");

    let fired = hook.0.lock().unwrap();
    assert_eq!(fired.len(), 2);
    assert_eq!(fired[0].0.message, "hook only");
    assert_eq!(fired[0].1, ["None+1", "Some(\"g\")+0"]);
    assert_eq!(fired[1].2, buf.take());
}

#[test]
fn config_level() {
    for (value, expected) in [
        ("", Level::Info),
        ("warn", Level::Warn),
        ("debug", Level::Debug),
    ] {
        let env = Env::from_pairs([("IMGPROXY_LOG_LEVEL", value)]);
        assert_eq!(Config::load_from_env(&env).unwrap().level, expected);
    }
}

#[test]
fn config_format() {
    for (value, expected) in [
        ("pretty", Format::Pretty),
        ("structured", Format::Structured),
        ("json", Format::Json),
        ("gcp", Format::Gcp),
    ] {
        let env = Env::from_pairs([("IMGPROXY_LOG_FORMAT", value)]);
        assert_eq!(Config::load_from_env(&env).unwrap().format, expected);
    }
}

#[test]
fn config_loads_and_validates_syslog() {
    let env = Env::from_pairs([
        ("IMGPROXY_SYSLOG_ENABLE", "true"),
        ("IMGPROXY_SYSLOG_NETWORK", "udp"),
    ]);
    let config = Config::load_from_env(&env).unwrap();
    assert!(config.syslog.enabled);
    assert!(config.validate().is_err());
    assert!(Config::default().validate().is_ok());
}

#[test]
fn syslog_config_level() {
    use imgproxy_logger_syslog::Level as SyslogLevel;

    for (log_level, syslog_level, expected) in [
        ("", "", SyslogLevel::Info),
        ("warn", "error", SyslogLevel::Error),
        ("", "debug", SyslogLevel::Debug),
        ("debug", "", SyslogLevel::Debug),
    ] {
        let env = Env::from_pairs([
            ("IMGPROXY_LOG_LEVEL", log_level),
            ("IMGPROXY_SYSLOG_LEVEL", syslog_level),
        ]);
        assert_eq!(Config::load_from_env(&env).unwrap().syslog.level, expected);
    }
}

#[test]
fn deprecation_message() {
    assert_eq!(
        crate::deprecation_message("A", "B", &[]),
        "A is deprecated, use B instead"
    );
    assert_eq!(
        crate::deprecation_message("A", "B", &["One", "Two"]),
        "A is deprecated, use B instead. One. Two"
    );
}

#[test]
fn time_value_as_text() {
    let expected = ZonedDateTime::try_from(local_time())
        .unwrap()
        .with_time_zone(TimeZone::system())
        .strftime("1984-01-02 03:04:05.000000006 %z %Z")
        .to_string();
    assert_eq!(Value::Time(local_time()).to_string(), expected);
}
