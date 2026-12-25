use std::any::Any;
use std::borrow::Cow;
use std::fmt::{Debug, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use imgproxy_color::Rgb;
use imgproxy_imagetype::Type;
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;
use serde_json::json;

/// How logs and monitoring see an option value. It replaces the runtime checks
/// that Go does on `any` (`slog.LogValuer`, `fmt.Stringer`, `reflect.Kind`).
#[derive(Clone, Debug, PartialEq)]
pub enum Repr<'a> {
    Bool(bool),
    Int(i64),
    Float(f64),
    /// A string, or a type that Go shows by its `String` method.
    Str(Cow<'a, str>),
    Time(SystemTime),
    /// Anything else (slices), already in the Go `%v` form.
    Other(String),
}

impl Repr<'_> {
    /// The Go `%v` form.
    pub fn to_text(&self) -> String {
        match self {
            Repr::Bool(v) => v.to_string(),
            Repr::Int(v) => v.to_string(),
            Repr::Float(v) => format_float(*v),
            Repr::Str(v) => v.to_string(),
            Repr::Time(v) => format_time(*v, "%Y-%m-%d %H:%M:%S%.f %z %Z"),
            Repr::Other(v) => v.clone(),
        }
    }
}

/// A value that [`Options`](crate::Options) can store.
///
/// The only integer type is `i64` and the only float type is `f64`, so that a
/// bare literal always gets the type that the getters expect.
///
/// Implement it in the crate that owns the type. An enum with a Go `String`
/// method needs `repr` only: return `Repr::Str` with its name.
pub trait OptionValue: Any + Debug + Send + Sync {
    fn repr(&self) -> Repr<'_>;

    /// The Go `json.Marshal` form. An empty name becomes `null`, as the Go
    /// enums do; `String` overrides this.
    fn to_json(&self) -> serde_json::Value {
        match self.repr() {
            Repr::Bool(v) => json!(v),
            Repr::Int(v) => json!(v),
            Repr::Float(v) => json_float(v),
            Repr::Str(v) if v.is_empty() => serde_json::Value::Null,
            Repr::Str(v) => json!(v),
            Repr::Time(v) => json!(format_rfc3339(v, TimeZone::system())),
            Repr::Other(v) => json!(v),
        }
    }

    fn type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

impl OptionValue for bool {
    fn repr(&self) -> Repr<'_> {
        Repr::Bool(*self)
    }
}

impl OptionValue for i64 {
    fn repr(&self) -> Repr<'_> {
        Repr::Int(*self)
    }
}

impl OptionValue for f64 {
    fn repr(&self) -> Repr<'_> {
        Repr::Float(*self)
    }
}

impl OptionValue for String {
    fn repr(&self) -> Repr<'_> {
        Repr::Str(self.as_str().into())
    }

    fn to_json(&self) -> serde_json::Value {
        json!(self)
    }
}

impl OptionValue for SystemTime {
    fn repr(&self) -> Repr<'_> {
        Repr::Time(*self)
    }
}

impl OptionValue for Type {
    fn repr(&self) -> Repr<'_> {
        Repr::Str(self.as_str().into())
    }
}

impl OptionValue for Rgb {
    fn repr(&self) -> Repr<'_> {
        Repr::Str(self.to_string().into())
    }

    /// Go `color.RGB` has no `MarshalJSON`, so it is a plain struct in JSON.
    fn to_json(&self) -> serde_json::Value {
        json!({"R": self.r, "G": self.g, "B": self.b})
    }
}

impl<T: OptionValue> OptionValue for Vec<T> {
    fn repr(&self) -> Repr<'_> {
        let items: Vec<String> = self.iter().map(|v| v.repr().to_text()).collect();
        Repr::Other(format!("[{}]", items.join(" ")))
    }

    fn to_json(&self) -> serde_json::Value {
        self.iter().map(OptionValue::to_json).collect()
    }
}

/// Go `%v` of a float: the shortest form, with an exponent below 1e-4 and from
/// 1e6.
fn format_float(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v.is_infinite() {
        return if v > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    if v == 0.0 || (1e-4..1e6).contains(&v.abs()) {
        return v.to_string();
    }

    let s = format!("{v:e}");
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let (sign, digits) = match exp.strip_prefix('-') {
        Some(digits) => ('-', digits),
        None => ('+', exp),
    };
    format!("{mantissa}e{sign}{digits:0>2}")
}

/// Go writes a whole float without the fraction part: `1`, not `1.0`.
fn json_float(v: f64) -> serde_json::Value {
    const MAX_EXACT: f64 = (1_i64 << 53) as f64;

    if v.fract() == 0.0 && v.abs() <= MAX_EXACT {
        json!(v as i64)
    } else {
        json!(v)
    }
}

/// Formats `t` in the local time zone, like Go does for `time.Unix`. The
/// timestamp comes from the URL, so a value that the calendar cannot show must
/// not panic: it is written as Unix seconds.
fn format_time(t: SystemTime, format: &str) -> String {
    format_time_in(t, TimeZone::system(), format)
}

/// Go `time.Time.MarshalJSON`: RFC 3339, with `Z` for a zero offset.
fn format_rfc3339(t: SystemTime, tz: TimeZone) -> String {
    let s = format_time_in(t, tz, "%Y-%m-%dT%H:%M:%S%.f%:z");
    match s.strip_suffix("+00:00") {
        Some(utc) => format!("{utc}Z"),
        None => s,
    }
}

fn format_time_in(t: SystemTime, tz: TimeZone, format: &str) -> String {
    let mut out = String::new();

    if let Ok(t) = ZonedDateTime::try_from(t)
        && write!(out, "{}", t.with_time_zone(tz).strftime(format)).is_ok()
    {
        return out;
    }

    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs().to_string(),
        Err(e) => format!("-{}", e.duration().as_secs()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_time_uses_z_for_utc() {
        let t = UNIX_EPOCH + std::time::Duration::from_secs(441_860_645);
        let east = TimeZone::fixed(jiff::tz::offset(2));

        assert_eq!(format_rfc3339(t, TimeZone::UTC), "1984-01-02T03:04:05Z");
        assert_eq!(format_rfc3339(t, east), "1984-01-02T05:04:05+02:00");
    }
    use std::time::Duration;

    #[test]
    fn floats_print_like_go() {
        for (v, expected) in [
            (0.0, "0"),
            (1.0, "1"),
            (-2.5, "-2.5"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (999999.5, "999999.5"),
            (1e6, "1e+06"),
            (1234567.5, "1.2345675e+06"),
            (1e21, "1e+21"),
            (-1.25e100, "-1.25e+100"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "+Inf"),
            (f64::NEG_INFINITY, "-Inf"),
        ] {
            assert_eq!(v.repr().to_text(), expected);
        }
    }

    #[test]
    fn json_forms() {
        assert_eq!(1.0.to_json().to_string(), "1");
        assert_eq!(2.71.to_json().to_string(), "2.71");
        assert_eq!(String::new().to_json(), json!(""));
        assert_eq!(Type::Unknown.to_json(), json!(null));
        assert_eq!(
            vec![Type::Png, Type::Jpeg].to_json(),
            json!(["png", "jpeg"])
        );
        assert_eq!(Rgb::RED.to_json(), json!({"R": 255, "G": 0, "B": 0}));
    }

    #[test]
    fn slices_print_like_go() {
        assert_eq!(
            vec![Type::Png, Type::Jpeg].repr(),
            Repr::Other("[png jpeg]".into())
        );
        assert_eq!(Vec::<i64>::new().repr().to_text(), "[]");
    }

    #[test]
    fn times_are_local_and_never_panic() {
        let t = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let expected = ZonedDateTime::try_from(t)
            .unwrap()
            .with_time_zone(TimeZone::system());

        assert_eq!(
            t.to_json()
                .as_str()
                .unwrap()
                .parse::<jiff::Timestamp>()
                .unwrap(),
            expected.timestamp()
        );
        assert!(
            t.repr()
                .to_text()
                .starts_with(&expected.strftime("%Y-%m-%d %H:%M:%S %z ").to_string())
        );

        let far = UNIX_EPOCH + Duration::from_secs(i64::MAX as u64);
        assert_eq!(far.repr().to_text(), i64::MAX.to_string());
    }
}
