use std::time::Duration;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_errorreport_common::hostname;

static IMGPROXY_HONEYBADGER_KEY: env::String = env::string("IMGPROXY_HONEYBADGER_KEY");
static IMGPROXY_HONEYBADGER_ENV: env::String = env::string("IMGPROXY_HONEYBADGER_ENV");

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
pub struct Config {
    /// The reporter is disabled if it is empty.
    pub key: String,
    pub env: String,

    // The settings below come from the variables of the Go SDK.
    pub endpoint: String,
    /// Zero for no limit.
    pub timeout: Duration,
    /// The start of the file names that is replaced in the stack.
    pub root: String,
    pub hostname: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            key: String::new(),
            env: "production".to_owned(),
            endpoint: "https://api.honeybadger.io".to_owned(),
            timeout: DEFAULT_TIMEOUT,
            root: std::env::current_dir()
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_default(),
            hostname: hostname(),
        }
    }
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        let mut c = Self::default();

        env::join([
            IMGPROXY_HONEYBADGER_KEY.parse(env, &mut c.key),
            IMGPROXY_HONEYBADGER_ENV.parse(env, &mut c.env),
        ])?;

        for (name, value) in [
            ("HONEYBADGER_ENDPOINT", &mut c.endpoint),
            ("HONEYBADGER_ROOT", &mut c.root),
            ("HONEYBADGER_HOSTNAME", &mut c.hostname),
        ] {
            if let Some(v) = env.get(name).filter(|v| !v.is_empty()) {
                v.clone_into(value);
            }
        }
        // The Go SDK ignores a value that does not parse.
        if let Some(timeout) = env.get("HONEYBADGER_TIMEOUT").and_then(parse_duration) {
            c.timeout = timeout;
        }

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

/// A number of nanoseconds or a Go duration such as `1m2.5s`. A negative
/// duration is no limit in Go, as zero.
fn parse_duration(value: &str) -> Option<Duration> {
    let nanos = value
        .parse::<i64>()
        .ok()
        .or_else(|| parse_go_duration(value))?;
    Some(Duration::from_nanos(u64::try_from(nanos).unwrap_or(0)))
}

/// Go `time.ParseDuration`, in nanoseconds. A plain number is not for it.
fn parse_go_duration(value: &str) -> Option<i64> {
    /// The size of the lowest negative duration.
    const LIMIT: u64 = 1 << 63;

    let negative = value.starts_with('-');
    let mut rest = value.strip_prefix(['-', '+']).unwrap_or(value);
    if rest.is_empty() {
        return None;
    }

    let split = |s: &'_ str, is_end: fn(char) -> bool| s.find(is_end).unwrap_or(s.len());
    let mut total = 0_u64;

    while !rest.is_empty() {
        let (whole, tail) = rest.split_at(split(rest, |c| !c.is_ascii_digit()));
        let (fraction, tail) = match tail.strip_prefix('.') {
            Some(tail) => tail.split_at(split(tail, |c| !c.is_ascii_digit())),
            None => ("", tail),
        };
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }

        let (unit, tail) = tail.split_at(split(tail, |c| c.is_ascii_digit() || c == '.'));
        let unit: u64 = match unit {
            "ns" => 1,
            "us" | "µs" | "μs" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "m" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            _ => return None,
        };

        let whole = if whole.is_empty() {
            0
        } else {
            whole.parse().ok()?
        };
        let fraction = scale_fraction(fraction, unit);

        total = unit
            .checked_mul(whole)
            .and_then(|nanos| nanos.checked_add(fraction))
            .and_then(|nanos| nanos.checked_add(total))
            .filter(|nanos| *nanos <= LIMIT)?;
        rest = tail;
    }

    if negative {
        0_i64.checked_sub_unsigned(total)
    } else {
        i64::try_from(total).ok()
    }
}

/// The digits after the point in units of `unit`, with the rounding of Go.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "the same conversions as in Go"
)]
fn scale_fraction(digits: &str, unit: u64) -> u64 {
    let mut value = 0_u64;
    let mut scale = 1.0;

    for digit in digits.bytes() {
        // Go ignores the digits that do not fit.
        if value > i64::MAX as u64 / 10 {
            break;
        }
        let next = value * 10 + u64::from(digit - b'0');
        if next > 1 << 63 {
            break;
        }
        value = next;
        scale *= 10.0;
    }
    (value as f64 * (unit as f64 / scale)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_durations_like_the_go_sdk() {
        for (value, expected) in [
            ("5s", Some(Duration::from_secs(5))),
            ("1m2.5s", Some(Duration::from_millis(62_500))),
            ("1500000000", Some(Duration::from_millis(1500))),
            ("250ms", Some(Duration::from_millis(250))),
            ("0", Some(Duration::ZERO)),
            ("-1s", Some(Duration::ZERO)),
            ("", None),
            ("1.5", None),
            ("s", None),
            ("5 s", None),
            (".5s", Some(Duration::from_millis(500))),
            ("1.s", Some(Duration::from_secs(1))),
            (".s", None),
            // More than 2^63 nanoseconds.
            ("3000000h", None),
            ("-3000000h", None),
            ("2562047h48m", None),
            (
                "2562047h47m",
                Some(Duration::from_secs(2_562_047 * 3600 + 47 * 60)),
            ),
            ("99999999999999999999h", None),
            ("9223372036854775793ns0.000000015s", None),
            (
                "9223372036854775792ns0.000000015s",
                Some(Duration::from_nanos(i64::MAX as u64)),
            ),
            ("0.000000015s", Some(Duration::from_nanos(15))),
            ("0.99999999999999999999999s", Some(Duration::from_secs(1))),
        ] {
            assert_eq!(parse_duration(value), expected, "{value}");
        }
    }

    #[test]
    fn load_from_env() {
        let c = Config::load_from_env(&Env::default()).unwrap();
        assert_eq!(c.env, "production");
        assert_eq!(c.endpoint, "https://api.honeybadger.io");
        assert_eq!(c.timeout, DEFAULT_TIMEOUT);
        assert!(!c.root.is_empty());

        let c = Config::load_from_env(&Env::from_pairs([
            ("IMGPROXY_HONEYBADGER_KEY", "key"),
            ("IMGPROXY_HONEYBADGER_ENV", "staging"),
            ("HONEYBADGER_ENDPOINT", "http://localhost"),
            ("HONEYBADGER_TIMEOUT", "bad"),
            ("HONEYBADGER_ROOT", "/app"),
            ("HONEYBADGER_HOSTNAME", "host"),
            // Without effect in Go: imgproxy sets the key and the environment.
            ("HONEYBADGER_API_KEY", "other"),
            ("HONEYBADGER_ENV", "other"),
        ]))
        .unwrap();
        assert_eq!((c.key.as_str(), c.env.as_str()), ("key", "staging"));
        assert_eq!(c.endpoint, "http://localhost");
        assert_eq!(c.timeout, DEFAULT_TIMEOUT);
        assert_eq!((c.root.as_str(), c.hostname.as_str()), ("/app", "host"));
    }
}
