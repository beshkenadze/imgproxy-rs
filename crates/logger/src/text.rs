//! The text forms that the Go standard library gives to scalar values.

use std::fmt::Write;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::ZonedDateTime;
use jiff::tz::TimeZone;

/// Go `time.Duration.String`.
pub fn format_duration(d: Duration) -> String {
    const MICRO: u128 = 1_000;
    const MILLI: u128 = 1_000_000;
    const SECOND: u128 = 1_000_000_000;

    let ns = d.as_nanos();
    match ns {
        0 => "0s".to_owned(),
        _ if ns < MICRO => format!("{ns}ns"),
        _ if ns < MILLI => format!("{}µs", with_fraction(ns, MICRO, 3)),
        _ if ns < SECOND => format!("{}ms", with_fraction(ns, MILLI, 6)),
        _ => {
            let minutes = ns / SECOND / 60;
            let seconds = with_fraction(ns % (60 * SECOND), SECOND, 9);
            match (minutes / 60, minutes % 60) {
                (0, 0) => format!("{seconds}s"),
                (0, m) => format!("{m}m{seconds}s"),
                (h, m) => format!("{h}h{m}m{seconds}s"),
            }
        }
    }
}

/// `v / unit`, where `unit` is ten to the power of `width`.
fn with_fraction(v: u128, unit: u128, width: usize) -> String {
    let s = format!("{}.{:0width$}", v / unit, v % unit);
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Go `strconv.FormatFloat(v, 'g', -1, 64)`.
pub(crate) fn format_float(v: f64) -> String {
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
    match exp.strip_prefix('-') {
        Some(exp) => format!("{mantissa}e-{exp:0>2}"),
        None => format!("{mantissa}e+{exp:0>2}"),
    }
}

/// Go `time.Time.Format` in the local time zone.
///
/// A time that the calendar cannot show, which a URL can ask for with the
/// `expires` option, is written as Unix seconds.
pub(crate) fn format_time(t: SystemTime, format: &str) -> String {
    format_time_in(t, TimeZone::system(), format)
}

fn format_time_in(t: SystemTime, tz: TimeZone, format: &str) -> String {
    let mut out = String::new();

    if let Ok(zoned) = ZonedDateTime::try_from(t)
        && write!(out, "{}", zoned.with_time_zone(tz).strftime(format)).is_ok()
    {
        return out;
    }

    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs().to_string(),
        Err(e) => format!("-{}", e.duration().as_secs()),
    }
}

/// Go `time.DateTime`.
pub(crate) fn format_date_time(t: SystemTime) -> String {
    format_time(t, "%Y-%m-%d %H:%M:%S")
}

/// Go `time.RFC3339`.
pub(crate) fn format_rfc3339(t: SystemTime) -> String {
    format_rfc3339_in(t, TimeZone::system())
}

fn format_rfc3339_in(t: SystemTime, tz: TimeZone) -> String {
    let mut s = format_time_in(t, tz, "%Y-%m-%dT%H:%M:%S%:z");
    if s.ends_with("+00:00") {
        s.truncate(s.len() - "+00:00".len());
        s.push('Z');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_offset() {
        let t = UNIX_EPOCH + Duration::from_millis(441_860_645_600);
        let east = TimeZone::fixed(jiff::tz::offset(2));

        assert_eq!(format_rfc3339_in(t, TimeZone::UTC), "1984-01-02T03:04:05Z");
        assert_eq!(format_rfc3339_in(t, east), "1984-01-02T05:04:05+02:00");
    }

    #[test]
    fn unrepresentable_time_does_not_panic() {
        let t = UNIX_EPOCH + Duration::from_secs(1 << 50);
        assert_eq!(format_date_time(t), (1_u64 << 50).to_string());
    }
}
