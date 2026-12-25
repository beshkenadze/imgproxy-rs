//! Go `http.ParseTime`: `time.Parse` with the three HTTP date layouts.
//!
//! Like Go, it does not check that the weekday matches the date and accepts any
//! year from 0 to 9999.

const SHORT_DAYS: &[&str] = &["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LONG_DAYS: &[&str] = &[
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const SHORT_MONTHS: &[&str] = &[
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Returns the instant as Unix seconds and nanoseconds, so that a later time
/// compares greater.
pub fn parse_http_time(text: &[u8]) -> Option<(i64, u32)> {
    [parse_rfc1123, parse_rfc850, parse_ansi_c]
        .into_iter()
        .find_map(|parse| parse(Cursor(text)))
}

/// Go `time.Parse(http.TimeFormat, text)`: the first layout alone.
pub fn parse_time_format(text: &[u8]) -> Option<(i64, u32)> {
    parse_rfc1123(Cursor(text))
}

/// `Mon, 02 Jan 2006 15:04:05 GMT`
fn parse_rfc1123(mut c: Cursor) -> Option<(i64, u32)> {
    c.lookup(SHORT_DAYS)?;
    c.skip(", ")?;
    let day = c.number(true)?;
    c.skip(" ")?;
    let month = c.lookup(SHORT_MONTHS)?;
    c.skip(" ")?;
    let year = c.long_year()?;
    c.skip(" ")?;
    let time = c.time()?;
    c.skip(" GMT")?;
    c.end()?;

    instant(year, month, day, time)
}

/// `Monday, 02-Jan-06 15:04:05 MST`
///
/// The zone does not change the instant. Go also ignores the offset of a zone,
/// unless the time zone of the server has an abbreviation with that name. That
/// case is not ported: HTTP dates are always in GMT.
fn parse_rfc850(mut c: Cursor) -> Option<(i64, u32)> {
    c.lookup(LONG_DAYS)?;
    c.skip(", ")?;
    let day = c.number(true)?;
    c.skip("-")?;
    let month = c.lookup(SHORT_MONTHS)?;
    c.skip("-")?;
    let year = c.short_year()?;
    c.skip(" ")?;
    let time = c.time()?;
    c.skip(" ")?;
    c.zone()?;
    c.end()?;

    instant(year, month, day, time)
}

/// `Mon Jan _2 15:04:05 2006`
fn parse_ansi_c(mut c: Cursor) -> Option<(i64, u32)> {
    c.lookup(SHORT_DAYS)?;
    c.skip(" ")?;
    let month = c.lookup(SHORT_MONTHS)?;
    c.skip(" ")?;
    let day = c.number(false)?;
    c.skip(" ")?;
    let time = c.time()?;
    c.skip(" ")?;
    let year = c.long_year()?;
    c.end()?;

    instant(year, month, day, time)
}

/// `time` is the seconds since midnight and the nanoseconds.
fn instant(year: i64, month: usize, day: i64, time: (i64, u32)) -> Option<(i64, u32)> {
    let leap = i64::from(year % 4 == 0 && (year % 100 != 0 || year % 400 == 0));
    let days_in = [31, 28 + leap, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=days_in[month]).contains(&day) {
        return None;
    }

    // Leap days before `year`, counted from year 0, which is a leap one.
    let leap_days = (year + 3) / 4 - (year + 99) / 100 + (year + 399) / 400;
    let days = year * 365 + leap_days + days_in[..month].iter().sum::<i64>() + day - 1;
    const DAYS_TO_EPOCH: i64 = 719_528;

    Some(((days - DAYS_TO_EPOCH) * 86_400 + time.0, time.1))
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(taken)
    }

    fn end(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }

    /// Skips `prefix`. A space in it matches a run of spaces.
    fn skip(&mut self, prefix: &str) -> Option<()> {
        for p in prefix.bytes() {
            self.0 = self.0.strip_prefix(&[p])?;
            if p == b' ' {
                self.0 = &self.0[count(self.0, |b| b == b' ')..];
            }
        }
        Some(())
    }

    /// Returns the index of the name that comes next, in any letter case.
    fn lookup(&mut self, names: &[&str]) -> Option<usize> {
        let i = names.iter().position(|name| {
            self.0
                .get(..name.len())
                .is_some_and(|text| text.eq_ignore_ascii_case(name.as_bytes()))
        })?;
        self.take(names[i].len())?;
        Some(i)
    }

    /// Reads a number of two digits, or of one if it is not `fixed`.
    fn number(&mut self, fixed: bool) -> Option<i64> {
        let len = count(self.0, |b| b.is_ascii_digit()).min(2);
        if len == 0 || (fixed && len == 1) {
            return None;
        }
        parse_int(self.take(len)?)
    }

    /// `15:04:05`, possibly with a fraction that the layouts don't mention.
    fn time(&mut self) -> Option<(i64, u32)> {
        let hour = self.number(false)?;
        self.skip(":")?;
        let min = self.number(true)?;
        self.skip(":")?;
        let sec = self.number(true)?;
        if hour >= 24 || min >= 60 || sec >= 60 {
            return None;
        }

        let mut nanos = 0;
        if let [b'.' | b',', fraction @ ..] = self.0
            && let len @ 1.. = count(fraction, |b| b.is_ascii_digit())
        {
            // Digits after the ninth one are dropped.
            let digits = fraction[..len].iter().map(|b| u32::from(b - b'0'));
            nanos = digits
                .chain(std::iter::repeat(0))
                .take(9)
                .fold(0, |nanos, digit| nanos * 10 + digit);
            self.0 = &fraction[len..];
        }

        Some(((hour * 60 + min) * 60 + sec, nanos))
    }

    fn long_year(&mut self) -> Option<i64> {
        self.take(4)
            .filter(|text| text[0].is_ascii_digit())
            .and_then(parse_int)
    }

    /// Go reads the two characters with `atoi`, so `-5` is a year too.
    fn short_year(&mut self) -> Option<i64> {
        let year = parse_int(self.take(2)?)?;
        Some(year + if year >= 69 { 1900 } else { 2000 })
    }

    /// Skips a zone abbreviation, see Go `parseTimeZone`.
    fn zone(&mut self) -> Option<()> {
        let upper = count(self.0, |b| b.is_ascii_uppercase());

        let len = match self.0 {
            [b'U', b'T', b'C', ..] => 3,
            [b'C', b'h', b'S', b'T', ..] | [b'M', b'e', b'S', b'T', ..] => 4,
            [b'G', b'M', b'T', offset @ ..] => 3 + signed_offset_len(offset).unwrap_or(0),
            // Go wants three characters of any zone, so `+3` is invalid.
            [b'+' | b'-', _, _, ..] => signed_offset_len(self.0)?,
            [_, _, _, _, b'T', ..] if upper == 5 => 5,
            [_, _, _, b'T', ..] | [b'W', b'I', b'T', b'A', ..] if upper == 4 => 4,
            _ if upper == 3 => 3,
            _ => return None,
        };

        self.take(len).map(|_| ())
    }
}

/// The length of a signed number from -23 to +23 at the start of `text`.
fn signed_offset_len(text: &[u8]) -> Option<usize> {
    let [b'+' | b'-', digits @ ..] = text else {
        return None;
    };
    let len = count(digits, |b| b.is_ascii_digit());

    (parse_int(&digits[..len])? <= 23).then_some(1 + len)
}

fn count(text: &[u8], pred: impl Fn(u8) -> bool) -> usize {
    text.iter().take_while(|b| pred(**b)).count()
}

/// Like Go `atoi`, accepts a sign.
fn parse_int(text: &[u8]) -> Option<i64> {
    std::str::from_utf8(text).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    type Case = (&'static str, Option<(i64, u32)>);

    /// The output of Go 1.27 `http.ParseTime` with `TZ=UTC`.
    const CASES: &[Case] = &[
        ("Mon, 02 Jan 2023 15:04:05 GMT", Some((1672671845, 0))),
        ("Tue, 02 Jan 2023 15:04:05 GMT", Some((1672671845, 0))),
        ("Wed, 31 Dec 1969 23:59:59 GMT", Some((-1, 0))),
        ("Thu, 01 Jan 1970 00:00:00 GMT", Some((0, 0))),
        ("Sat, 01 Jan 0000 00:00:00 GMT", Some((-62167219200, 0))),
        ("Fri, 31 Dec 9999 23:59:59 GMT", Some((253402300799, 0))),
        ("mON, 02 jAN 2023 15:04:05 GMT", Some((1672671845, 0))),
        ("Mon,  02  Jan  2023  15:04:05  GMT", Some((1672671845, 0))),
        ("Mon, 02 Jan 2023 5:04:05 GMT", Some((1672635845, 0))),
        (
            "Mon, 02 Jan 2023 15:04:05.5 GMT",
            Some((1672671845, 500000000)),
        ),
        (
            "Mon, 02 Jan 2023 15:04:05,1234567899 GMT",
            Some((1672671845, 123456789)),
        ),
        ("Thu, 29 Feb 2024 00:00:00 GMT", Some((1709164800, 0))),
        ("Tue, 29 Feb 2000 00:00:00 GMT", Some((951782400, 0))),
        ("Wed, 29 Feb 2023 00:00:00 GMT", None),
        ("Thu, 29 Feb 1900 00:00:00 GMT", None),
        ("Mon, 2 Jan 2023 15:04:05 GMT", None),
        ("Mon, 00 Jan 2023 15:04:05 GMT", None),
        ("Mon, 32 Jan 2023 15:04:05 GMT", None),
        ("Mon, 31 Apr 2023 15:04:05 GMT", None),
        ("Mon, 02 Jan 2023 24:04:05 GMT", None),
        ("Mon, 02 Jan 2023 15:60:05 GMT", None),
        ("Mon, 02 Jan 2023 15:04:60 GMT", None),
        ("Mon, 02 Jan 2023 15:4:05 GMT", None),
        ("Mon, 02 Jan 2023 15:04:05. GMT", None),
        ("Mon, 02 Jan 2023 15:04:05 gmt", None),
        ("Mon, 02 Jan 2023 15:04:05 UTC", None),
        ("Mon, 02 Jan 2023 15:04:05", None),
        ("Mon, 02 Jan 2023 15:04:05 GMT ", None),
        (" Mon, 02 Jan 2023 15:04:05 GMT", None),
        ("Mon,02 Jan 2023 15:04:05 GMT", None),
        ("Mon, 02 Jan 12023 15:04:05 GMT", None),
        ("Mon, 02 Jan 202 15:04:05 GMT", None),
        ("Monday, 02 Jan 2023 15:04:05 GMT", None),
        ("Xyz, 02 Jan 2023 15:04:05 GMT", None),
        ("Mon, 02 Xyz 2023 15:04:05 GMT", None),
        ("Mon, 02 January 2023 15:04:05 GMT", None),
        ("Monday, 02-Jan-23 15:04:05 GMT", Some((1672671845, 0))),
        ("Friday, 02-Jan-23 15:04:05 GMT", Some((1672671845, 0))),
        ("Sunday, 06-Nov-68 08:49:37 GMT", Some((3119417377, 0))),
        ("Sunday, 06-Nov-69 08:49:37 GMT", Some((-4806623, 0))),
        ("Sunday, 06-Nov-94 08:49:37 GMT", Some((784111777, 0))),
        ("Sunday, 06-Nov-00 08:49:37 GMT", Some((973500577, 0))),
        ("Sunday, 06-Nov-+5 08:49:37 GMT", Some((1131266977, 0))),
        ("Sunday, 06-Nov--5 08:49:37 GMT", Some((815647777, 0))),
        (
            "Monday, 02-Jan-23 15:04:05.25 GMT",
            Some((1672671845, 250000000)),
        ),
        ("Monday, 02-Jan-23 15:04:05 UTC", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 EST", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 CEST", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 WITA", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 AMSST", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 ChST", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 MeST", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 GMT+3", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 GMT-11", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 GMT+0023", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 GMT+0", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 +03", Some((1672671845, 0))),
        ("Monday, 02-Jan-23 15:04:05 +3", None),
        ("Monday, 02-Jan-23 15:04:05 +0", None),
        ("Monday, 02-Jan-23 15:04:05 -0300", None),
        ("Monday, 02-Jan-23 15:04:05 GMT+24", None),
        ("Monday, 02-Jan-23 15:04:05 GMT+", None),
        ("Monday, 02-Jan-23 15:04:05 +", None),
        ("Monday, 02-Jan-23 15:04:05 +99999999999999999999", None),
        ("Monday, 02-Jan-23 15:04:05 UTCT", None),
        ("Monday, 02-Jan-23 15:04:05 ABCD", None),
        ("Monday, 02-Jan-23 15:04:05 ABCDE", None),
        ("Monday, 02-Jan-23 15:04:05 ABCDET", None),
        ("Monday, 02-Jan-23 15:04:05 AB", None),
        ("Monday, 02-Jan-23 15:04:05 gmt", None),
        ("Monday, 02-Jan-23 15:04:05", None),
        ("Monday, 02-Jan-2023 15:04:05 GMT", None),
        ("Monday, 2-Jan-23 15:04:05 GMT", None),
        ("Mon, 02-Jan-23 15:04:05 GMT", None),
        ("Tuesday, 29-Feb-23 15:04:05 GMT", None),
        ("Mon Jan  2 15:04:05 2023", Some((1672671845, 0))),
        ("Mon Jan 02 15:04:05 2023", Some((1672671845, 0))),
        ("Mon Jan 2 15:04:05 2023", Some((1672671845, 0))),
        ("Mon Jan 12 15:04:05 2023", Some((1673535845, 0))),
        ("Sun Jan    2 15:04:05 2023", Some((1672671845, 0))),
        ("Wed Dec 31 23:59:59 1969", Some((-1, 0))),
        ("Mon Jan  2 5:04:05.75 2023", Some((1672635845, 750000000))),
        ("Mon Jan  2 15:04:05 2023 GMT", None),
        ("Mon Jan  2 15:04:05 23", None),
        ("Mon Jan 32 15:04:05 2023", None),
        ("Mon Feb 29 15:04:05 2023", None),
        ("Mon Jan  2 15:04:05", None),
        ("Mon Jan  2 15:04:05 +023", None),
        ("", None),
        (" ", None),
        ("Mon", None),
        ("yesterday", None),
        ("2023-01-02T15:04:05Z", None),
        ("1672671845", None),
    ];

    #[test]
    fn parse_time_like_go() {
        let failed: Vec<_> = CASES
            .iter()
            .map(|(text, expected)| (text, expected, parse_http_time(text.as_bytes())))
            .filter(|(_, expected, got)| *expected != got)
            .collect();

        assert!(failed.is_empty(), "(text, Go, Rust): {failed:#?}");
    }

    #[test]
    fn non_ascii_is_invalid() {
        assert_eq!(parse_http_time(b"Mon, 02 Jan 2023 15:04:05 GM\xff"), None);
        assert_eq!(parse_http_time(b"\xffon, 02 Jan 2023 15:04:05 GMT"), None);
    }
}
