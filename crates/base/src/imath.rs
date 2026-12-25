//! Port of the Go `imath` package. Go `int` is `i64` everywhere in this port.

pub fn min_non_zero(a: i64, b: i64) -> i64 {
    match (a, b) {
        (0, _) => b,
        (_, 0) => a,
        _ => a.min(b),
    }
}

pub fn round(a: f64) -> i64 {
    a.round() as i64
}

pub fn round_to_even(a: f64) -> i64 {
    a.round_ties_even() as i64
}

pub fn scale(a: i64, scale: f64) -> i64 {
    if a == 0 { 0 } else { round(a as f64 * scale) }
}

pub fn scale_to_even(a: i64, scale: f64) -> i64 {
    if a == 0 {
        0
    } else {
        round_to_even(a as f64 * scale)
    }
}

pub fn shrink(a: i64, shrink: f64) -> i64 {
    if a == 0 { 0 } else { round(a as f64 / shrink) }
}

pub fn shrink_to_even(a: i64, shrink: f64) -> i64 {
    if a == 0 {
        0
    } else {
        round_to_even(a as f64 / shrink)
    }
}

pub fn non_zero<T: Default + PartialEq>(a: T, b: T) -> T {
    if a != T::default() { a } else { b }
}

/// Go `math.Min`: a NaN wins, unlike `f64::min`. The built-in `min` of Go
/// differs from it only for `(-Inf, NaN)`.
pub fn min_f64(x: f64, y: f64) -> f64 {
    if x == f64::NEG_INFINITY || y == f64::NEG_INFINITY {
        f64::NEG_INFINITY
    } else if x.is_nan() || y.is_nan() {
        f64::NAN
    } else if x == 0.0 && x == y {
        if x.is_sign_negative() { x } else { y }
    } else if x < y {
        x
    } else {
        y
    }
}

/// Go `math.Max`: a NaN wins, unlike `f64::max`.
pub fn max_f64(x: f64, y: f64) -> f64 {
    if x == f64::INFINITY || y == f64::INFINITY {
        f64::INFINITY
    } else if x.is_nan() || y.is_nan() {
        f64::NAN
    } else if x == 0.0 && x == y {
        if x.is_sign_negative() { y } else { x }
    } else if x > y {
        x
    } else {
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_non_zero_ignores_zero() {
        assert_eq!(min_non_zero(0, 5), 5);
        assert_eq!(min_non_zero(5, 0), 5);
        assert_eq!(min_non_zero(3, 5), 3);
        assert_eq!(min_non_zero(0, 0), 0);
    }

    #[test]
    fn rounding_matches_go_math() {
        assert_eq!(round(2.5), 3);
        assert_eq!(round(-2.5), -3);
        assert_eq!(round_to_even(2.5), 2);
        assert_eq!(round_to_even(3.5), 4);
    }

    #[test]
    fn scale_and_shrink_keep_zero() {
        assert_eq!(scale(0, 2.0), 0);
        assert_eq!(scale(5, 0.5), 3);
        assert_eq!(scale_to_even(5, 0.5), 2);
        assert_eq!(shrink(0, 2.0), 0);
        assert_eq!(shrink(5, 2.0), 3);
        assert_eq!(shrink_to_even(5, 2.0), 2);
    }

    #[test]
    fn non_zero_prefers_the_first_value() {
        assert_eq!(non_zero(0, 7), 7);
        assert_eq!(non_zero(3, 7), 3);
        assert_eq!(non_zero(0.0, 1.5), 1.5);
    }

    #[test]
    fn min_max_f64_follow_go() {
        assert!(min_f64(f64::NAN, 1.0).is_nan());
        assert!(min_f64(1.0, f64::NAN).is_nan());
        assert!(max_f64(f64::NAN, 1.0).is_nan());
        assert!(max_f64(1.0, f64::NAN).is_nan());
        assert_eq!(min_f64(f64::NEG_INFINITY, f64::NAN), f64::NEG_INFINITY);
        assert_eq!(max_f64(f64::NAN, f64::INFINITY), f64::INFINITY);
        assert_eq!(min_f64(2.0, 1.0), 1.0);
        assert_eq!(max_f64(2.0, 1.0), 2.0);
        assert!(min_f64(0.0, -0.0).is_sign_negative());
        assert!(max_f64(-0.0, 0.0).is_sign_positive());
    }
}
