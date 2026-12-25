use std::fmt;

use imgproxy_env as env;
use imgproxy_options::{OptionValue, Repr};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GravityType {
    #[default]
    Unknown,
    Center,
    North,
    East,
    South,
    West,
    NorthWest,
    NorthEast,
    SouthWest,
    SouthEast,
    Smart,
    FocusPoint,
    /// This one and the ones below it are watermark gravity types.
    Replicate,
}

pub const GRAVITY_TYPES: &[(&str, GravityType)] = &[
    ("ce", GravityType::Center),
    ("no", GravityType::North),
    ("ea", GravityType::East),
    ("so", GravityType::South),
    ("we", GravityType::West),
    ("nowe", GravityType::NorthWest),
    ("noea", GravityType::NorthEast),
    ("sowe", GravityType::SouthWest),
    ("soea", GravityType::SouthEast),
    ("sm", GravityType::Smart),
    ("fp", GravityType::FocusPoint),
    ("re", GravityType::Replicate),
];

pub const CROP_GRAVITY_TYPES: &[GravityType] = &[
    GravityType::Smart,
    GravityType::FocusPoint,
    GravityType::Center,
    GravityType::North,
    GravityType::East,
    GravityType::South,
    GravityType::West,
    GravityType::NorthWest,
    GravityType::NorthEast,
    GravityType::SouthWest,
    GravityType::SouthEast,
];

pub const EXTEND_GRAVITY_TYPES: &[GravityType] = &[
    GravityType::FocusPoint,
    GravityType::Center,
    GravityType::North,
    GravityType::East,
    GravityType::South,
    GravityType::West,
    GravityType::NorthWest,
    GravityType::NorthEast,
    GravityType::SouthWest,
    GravityType::SouthEast,
];

pub const WATERMARK_GRAVITY_TYPES: &[GravityType] = &[
    GravityType::Replicate,
    GravityType::Center,
    GravityType::North,
    GravityType::East,
    GravityType::South,
    GravityType::West,
    GravityType::NorthWest,
    GravityType::NorthEast,
    GravityType::SouthWest,
    GravityType::SouthEast,
];

impl GravityType {
    /// The URL name; empty for [`GravityType::Unknown`] (Go `String`).
    pub fn as_str(self) -> &'static str {
        env::enum_name(GRAVITY_TYPES, &self, "")
    }
}

impl fmt::Display for GravityType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl OptionValue for GravityType {
    fn repr(&self) -> Repr<'_> {
        Repr::Str(self.as_str().into())
    }
}
