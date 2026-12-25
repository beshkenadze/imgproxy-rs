//! The text exposition format of the Go `expfmt` package.

use std::fmt::Write;

use crate::metrics::{Family, Sample};

/// How names that are not valid in the legacy format are written.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Escaping {
    AllowUtf8,
    #[default]
    Underscores,
    Dots,
    Values,
}

impl Escaping {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "allow-utf-8" => Some(Self::AllowUtf8),
            "underscores" => Some(Self::Underscores),
            "dots" => Some(Self::Dots),
            "values" => Some(Self::Values),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::AllowUtf8 => "allow-utf-8",
            Self::Underscores => "underscores",
            Self::Dots => "dots",
            Self::Values => "values",
        }
    }

    /// Go `EscapeMetricFamily`: with every scheme, valid names stay as they are.
    fn escape(self, name: &str) -> String {
        if self == Self::AllowUtf8 || is_legacy_name(name) {
            return name.to_owned();
        }

        let mut out = String::new();
        if self == Self::Values {
            out.push_str("U__");
        }

        for (i, c) in name.char_indices() {
            match (self, c) {
                (Self::Dots | Self::Values, '_') => out.push_str("__"),
                (Self::Dots, '.') => out.push_str("_dot_"),
                _ if is_legacy_char(c, i) => out.push(c),
                (Self::Dots, _) => out.push_str("__"),
                (Self::Values, _) => {
                    let _ = write!(out, "_{:x}_", u32::from(c));
                }
                _ => out.push('_'),
            }
        }

        out
    }
}

fn is_legacy_char(c: char, i: usize) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == ':' || (c.is_ascii_digit() && i > 0)
}

fn is_legacy_name(name: &str) -> bool {
    !name.is_empty() && name.char_indices().all(|(i, c)| is_legacy_char(c, i))
}

pub(crate) fn encode(families: &[Family], escaping: Escaping) -> String {
    let mut out = String::new();

    for family in families {
        let name = escaping.escape(&family.name);
        let quoted = if is_legacy_name(&name) {
            name.clone()
        } else {
            format!("\"{}\"", escape_string(&name))
        };

        let _ = writeln!(out, "# HELP {quoted} {}", family.help);
        let _ = writeln!(out, "# TYPE {quoted} {}", family.kind.name());

        for sample in &family.samples {
            write_sample(&mut out, &name, sample);
        }
    }

    out
}

fn write_sample(out: &mut String, name: &str, sample: &Sample) {
    let name = format!("{name}{}", sample.suffix);
    let mut separator = '{';

    if is_legacy_name(&name) {
        out.push_str(&name);
    } else {
        // Such a name goes inside the braces.
        let _ = write!(out, "{{\"{}\"", escape_string(&name));
        separator = ',';
    }

    if let Some((label, value)) = &sample.label {
        let _ = write!(out, "{separator}{label}=\"{}\"", escape_string(value));
        separator = ',';
    }
    if let Some(le) = sample.le {
        let _ = write!(out, "{separator}le=\"{}\"", format_float(le));
        separator = ',';
    }
    if separator == ',' {
        out.push('}');
    }

    let _ = writeln!(out, " {}", format_float(sample.value));
}

fn escape_string(s: &str) -> String {
    s.replace('\\', r"\\")
        .replace('\n', r"\n")
        .replace('"', "\\\"")
}

/// Go `strconv.FormatFloat(f, 'g', -1, 64)`: the shortest digits, with an
/// exponent below 1e-4 and from 1e6.
pub(crate) fn format_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }

    let scientific = format!("{f:e}");
    let (mantissa, exp) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);

    if f != 0.0 && !(-4..6).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp.abs())
    } else {
        f.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_floats_as_go() {
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../testdata/http.json")).unwrap();
        let floats = data["floats"].as_object().unwrap();
        assert!(!floats.is_empty());

        for (bits, want) in floats {
            let f = f64::from_bits(bits.parse().unwrap());
            assert_eq!(format_float(f), want.as_str().unwrap());
        }
        assert_eq!(format_float(f64::INFINITY), "+Inf");
        assert_eq!(format_float(0.0), "0");
    }
}
