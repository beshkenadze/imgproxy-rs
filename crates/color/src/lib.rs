//! Port of the Go `vips/color` package.

use std::fmt;

use imgproxy_base::errctx;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);
    pub const GRAY: Rgb = Rgb::new(127, 127, 127);
    pub const RED: Rgb = Rgb::new(255, 0, 0);
    pub const GREEN: Rgb = Rgb::new(0, 255, 0);
    pub const BLUE: Rgb = Rgb::new(0, 0, 255);
    pub const CYAN: Rgb = Rgb::new(0, 255, 255);
    pub const YELLOW: Rgb = Rgb::new(255, 255, 0);
    pub const MAGENTA: Rgb = Rgb::new(255, 0, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses `rgb` or `rrggbb` hex digits, without a leading `#`.
    pub fn from_hex(hexcolor: &str) -> errctx::Result<Self> {
        let digits: Option<Vec<u8>> = hexcolor
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect();

        match digits.as_deref() {
            Some(&[r, g, b]) => Ok(Self::new(r * 17, g * 17, b * 17)),
            Some(&[r1, r2, g1, g2, b1, b2]) => {
                Ok(Self::new(r1 << 4 | r2, g1 << 4 | g2, b1 << 4 | b2))
            }
            _ => Err(new_color_error(format!("Invalid hex color: {hexcolor}"))),
        }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[derive(Debug)]
pub struct ColorError(String);

impl fmt::Display for ColorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ColorError {}

fn new_color_error(msg: String) -> errctx::Error {
    errctx::Error::new(ColorError(msg)).with_should_report(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_long_and_short_hex() {
        assert_eq!(Rgb::from_hex("ff8000").unwrap(), Rgb::new(255, 128, 0));
        assert_eq!(Rgb::from_hex("FF8000").unwrap(), Rgb::new(255, 128, 0));
        assert_eq!(Rgb::from_hex("f80").unwrap(), Rgb::new(255, 136, 0));
        assert_eq!(Rgb::from_hex("000").unwrap(), Rgb::BLACK);
        assert_eq!(Rgb::from_hex("fff").unwrap(), Rgb::WHITE);
    }

    #[test]
    fn rejects_everything_else() {
        for input in [
            "", "ff", "ffff", "fffff", "fffffff", "ggg", "#fff", "ff 000", "ффф",
        ] {
            let err = Rgb::from_hex(input).unwrap_err();

            assert!(err.is::<ColorError>(), "{input:?}");
            assert!(!err.should_report());
            assert_eq!(err.to_string(), format!("Invalid hex color: {input}"));
        }
    }

    #[test]
    fn displays_as_lowercase_hex_with_hash() {
        assert_eq!(Rgb::new(255, 128, 0).to_string(), "#ff8000");
        assert_eq!(Rgb::GRAY.to_string(), "#7f7f7f");
    }
}
