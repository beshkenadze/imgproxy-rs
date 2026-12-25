//! Number parsers that accept exactly what the Go `strconv` functions of the
//! same names accept. The parser never shows their errors, hence `Option`.

pub(crate) fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

/// Go `Atoi` and `ParseInt(s, 10, 64)`.
pub(crate) fn parse_int(s: &str) -> Option<i64> {
    s.parse().ok()
}

/// Go `ParseUint(s, 10, 8)`.
pub(crate) fn parse_uint8(s: &str) -> Option<u8> {
    if s.starts_with('+') {
        return None;
    }
    s.parse().ok()
}

/// Go `ParseFloat(s, 64)`. An overflow is an error, an underflow is a zero.
pub(crate) fn parse_float(s: &str) -> Option<f64> {
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);

    if !underscores_ok(unsigned) {
        return None;
    }

    if has_hex_prefix(unsigned) {
        let f = parse_hex_float(&unsigned[2..])?;
        return Some(if s.starts_with('-') { -f } else { f });
    }

    let f: f64 = s.replace('_', "").parse().ok()?;

    let signed_nan = f.is_nan() && unsigned.len() < s.len();
    let overflow = f.is_infinite() && s.contains(|c: char| c.is_ascii_digit());
    (!signed_nan && !overflow).then_some(f)
}

fn has_hex_prefix(s: &str) -> bool {
    s.starts_with("0x") || s.starts_with("0X")
}

/// Go `underscoreOK`: an underscore separates two digits, or the base prefix
/// and a digit. `s` has no sign.
fn underscores_ok(s: &str) -> bool {
    #[derive(PartialEq)]
    enum Saw {
        Digit,
        Underscore,
        Other,
    }

    let hex = has_hex_prefix(s);
    let mut saw = Saw::Other;
    let mut digits = s;

    for prefix in ["0b", "0B", "0o", "0O", "0x", "0X"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            saw = Saw::Digit;
            digits = rest;
        }
    }

    for b in digits.bytes() {
        saw = match b {
            b'0'..=b'9' => Saw::Digit,
            _ if hex && b.is_ascii_hexdigit() => Saw::Digit,
            b'_' if saw == Saw::Digit => Saw::Underscore,
            b'_' => return false,
            _ if saw == Saw::Underscore => return false,
            _ => Saw::Other,
        };
    }

    saw != Saw::Underscore
}

/// Parses what follows `0x`: `hex digits [. hex digits] p [sign] digits`.
fn parse_hex_float(s: &str) -> Option<f64> {
    let s = s.replace('_', "");
    // The exponent is mandatory.
    let (mantissa_digits, exp_digits) = s.split_once(['p', 'P'])?;
    let (int_digits, frac_digits) = mantissa_digits
        .split_once('.')
        .unwrap_or((mantissa_digits, ""));

    if int_digits.is_empty() && frac_digits.is_empty() {
        return None;
    }

    let mut mantissa: u64 = 0;
    // Counts the bits that do not fit in the mantissa and the fraction bits.
    let mut exp: i64 = -4 * frac_digits.len() as i64;

    for c in int_digits.chars().chain(frac_digits.chars()) {
        let digit = u64::from(c.to_digit(16)?);
        if mantissa >> 60 == 0 {
            mantissa = mantissa << 4 | digit;
        } else {
            // The lowest bit tells the rounding that non-zero bits are lost.
            mantissa |= u64::from(digit != 0);
            exp += 4;
        }
    }

    let (exp_negative, exp_digits) = match exp_digits.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, exp_digits.strip_prefix('+').unwrap_or(exp_digits)),
    };
    if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    // Like Go, stop reading the exponent once it is out of any range.
    let e = exp_digits.bytes().fold(0, |e, b| {
        if e < 10_000 {
            e * 10 + i64::from(b - b'0')
        } else {
            e
        }
    });
    exp += if exp_negative { -e } else { e };

    compose_float(mantissa, exp)
}

/// Rounds `mantissa * 2^exp` to the nearest even `f64`; `None` on overflow.
/// The lowest bit of a mantissa with more than 60 bits may be sticky.
fn compose_float(mut mantissa: u64, mut exp: i64) -> Option<f64> {
    const MANTISSA_BITS: i64 = 52;
    const MIN_EXP: i64 = -1022;
    const MAX_EXP: i64 = 1023;

    if mantissa == 0 {
        return Some(0.0);
    }

    // The exponent of the leading bit, once it is the highest bit of the u64.
    let shift = mantissa.leading_zeros();
    mantissa <<= shift;
    exp += 63 - i64::from(shift);
    if exp > MAX_EXP {
        return None;
    }

    // A subnormal number keeps fewer bits.
    let subnormal = (MIN_EXP - exp).max(0);
    let dropped = 63 - MANTISSA_BITS + subnormal;
    if dropped > 64 {
        return Some(0.0);
    }

    let wide = u128::from(mantissa);
    let half = 1_u128 << (dropped - 1);
    let mut kept = (wide >> dropped) as u64;
    let rest = wide & ((1 << dropped) - 1);
    if rest > half || (rest == half && kept & 1 == 1) {
        kept += 1;
    }

    // `kept` includes the implicit bit of a normal number, so adding it to the
    // exponent bits also carries a round-up into the exponent.
    let biased = (exp.max(MIN_EXP) - MIN_EXP) as u64;
    let f = f64::from_bits((biased << MANTISSA_BITS) + kept);
    f.is_finite().then_some(f)
}
