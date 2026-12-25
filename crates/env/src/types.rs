//! The descriptor kinds. A type alias stands for the Go `XxxVar`, the
//! function of the same name in snake case for the Go constructor.
//!
//! The aliases shadow prelude names, so use them qualified: `env::String`.

use std::collections::HashMap;
use std::string::String as StdString;

use imgproxy_imagetype::Type;
use regex::Regex;
use time::OffsetDateTime;

use crate::Desc;
use crate::desc::Parser;
use crate::parsers::{self, UrlReplacement};

pub type String = Desc<StdString>;
pub type Bool = Desc<bool>;
pub type Int = Desc<i64>;
pub type Float = Desc<f64>;
/// A signed duration, as in Go: validation has to see negative values.
pub type Duration = Desc<time::Duration>;
pub type StringSlice = Desc<Vec<StdString>>;
pub type ImageTypes = Desc<Vec<Type>>;
pub type ImageTypesQuality = Desc<HashMap<Type, i64>>;
pub type UrlPatterns = Desc<Vec<Regex>>;
pub type HexSlice = Desc<Vec<Vec<u8>>>;
pub type StringMap = Desc<HashMap<StdString, StdString>>;
pub type Enum<T> = Desc<T>;
pub type UrlReplacements = Desc<Vec<UrlReplacement>>;
/// `None` stands for the Go zero time.
pub type DateTime = Desc<Option<OffsetDateTime>>;
pub type ExistingFilePath = Desc<StdString>;

pub const fn string(name: &'static str) -> String {
    Desc::new(name, Some("string"), Parser::Value(parsers::parse_string))
}

/// Maps the keys of `map`, which must be lowercase, to its values. The value
/// is matched without regard to case.
pub const fn enum_<T: Clone>(name: &'static str, map: &'static [(&'static str, T)]) -> Enum<T> {
    Desc::new(name, None, Parser::Enum(map, T::clone))
}

/// The first key of `map` whose value equals `value`, or `fallback`.
pub fn enum_name<T: PartialEq>(
    map: &[(&'static str, T)],
    value: &T,
    fallback: &'static str,
) -> &'static str {
    map.iter()
        .find(|(_, v)| v == value)
        .map_or(fallback, |(name, _)| name)
}

pub const fn bool(name: &'static str) -> Bool {
    Desc::new(name, Some("bool"), Parser::Value(parsers::parse_bool))
}

pub const fn float(name: &'static str) -> Float {
    Desc::new(name, Some("float"), Parser::Value(parsers::parse_float))
}

pub const fn int(name: &'static str) -> Int {
    Desc::new(name, Some("int"), Parser::Value(parsers::parse_int))
}

/// A float that is multiplied by 1,000,000.
pub const fn mega_int(name: &'static str) -> Int {
    Desc::new(
        name,
        Some("float, multiplied by 1,000,000 internally"),
        Parser::Value(parsers::parse_mega_int),
    )
}

/// An integer number of seconds.
pub const fn duration(name: &'static str) -> Duration {
    Desc::new(
        name,
        Some("seconds"),
        Parser::Value(parsers::parse_duration),
    )
}

/// An integer number of milliseconds.
pub const fn duration_millis(name: &'static str) -> Duration {
    Desc::new(
        name,
        Some("milliseconds"),
        Parser::Value(parsers::parse_duration_millis),
    )
}

pub const fn string_slice(name: &'static str) -> StringSlice {
    Desc::new(
        name,
        Some("comma-separated strings"),
        Parser::Value(parsers::parse_string_slice),
    )
}

/// A URL path without the query, the fragment and the trailing slash, and
/// with a leading slash.
pub const fn url_path(name: &'static str) -> String {
    Desc::new(
        name,
        Some("URL path"),
        Parser::Value(parsers::parse_url_path),
    )
}

pub const fn image_types(name: &'static str) -> ImageTypes {
    Desc::new(
        name,
        Some("comma-separated image formats"),
        Parser::Value(parsers::parse_image_types),
    )
}

pub const fn image_types_quality(name: &'static str) -> ImageTypesQuality {
    Desc::new(
        name,
        Some("format=quality pairs (e.g. jpg=80,webp=90)"),
        Parser::Value(parsers::parse_image_types_quality),
    )
}

pub const fn url_patterns(name: &'static str) -> UrlPatterns {
    Desc::new(
        name,
        Some("comma-separated wildcard patterns"),
        Parser::Value(parsers::parse_url_patterns),
    )
}

pub const fn hex_slice(name: &'static str) -> HexSlice {
    Desc::new(
        name,
        Some("comma-separated hex-encoded strings"),
        Parser::Value(parsers::parse_hex_slice),
    )
}

pub const fn string_map(name: &'static str) -> StringMap {
    Desc::new(
        name,
        Some("key=value pairs separated by semicolons"),
        Parser::Value(parsers::parse_string_map),
    )
}

/// A list whose separator is the value of the `separator` variable.
pub const fn string_slice_sep(name: &'static str, separator: &String) -> StringSlice {
    Desc::new(
        name,
        Some("separated list of strings"),
        Parser::SplitBy {
            separator_name: separator.name,
            build: std::convert::identity,
        },
    )
}

/// The lines of the file at the given path, without blank lines and lines
/// that start with `#`.
pub const fn string_slice_file(name: &'static str) -> StringSlice {
    Desc::new(
        name,
        Some("path to file with one entry per line"),
        Parser::Value(parsers::parse_string_slice_file),
    )
}

pub const fn url_replacements(name: &'static str) -> UrlReplacements {
    Desc::new(
        name,
        Some("semicolon-separated key=value pairs where key is a wildcard pattern"),
        Parser::Value(parsers::parse_url_replacements),
    )
}

pub const fn date_time(name: &'static str) -> DateTime {
    Desc::new(
        name,
        Some("RFC3339 date-time string"),
        Parser::Value(parsers::parse_date_time),
    )
}

pub const fn existing_file_path(name: &'static str) -> ExistingFilePath {
    Desc::new(
        name,
        Some("path to an existing file"),
        Parser::Value(parsers::parse_existing_file_path),
    )
}
