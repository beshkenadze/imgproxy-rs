use std::fmt;

use imgproxy_env as env;
use imgproxy_options::{OptionValue, Repr};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResizeType {
    #[default]
    Fit,
    Fill,
    FillDown,
    Force,
    Auto,
}

pub const RESIZE_TYPES: &[(&str, ResizeType)] = &[
    ("fit", ResizeType::Fit),
    ("fill", ResizeType::Fill),
    ("fill-down", ResizeType::FillDown),
    ("force", ResizeType::Force),
    ("auto", ResizeType::Auto),
];

impl ResizeType {
    /// The URL name (Go `String`).
    pub fn as_str(self) -> &'static str {
        env::enum_name(RESIZE_TYPES, &self, "")
    }
}

impl fmt::Display for ResizeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl OptionValue for ResizeType {
    fn repr(&self) -> Repr<'_> {
        Repr::Str(self.as_str().into())
    }
}
