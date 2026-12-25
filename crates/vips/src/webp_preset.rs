use std::fmt;

use imgproxy_env as env;

use crate::ffi;

/// WebP preset to use when saving WebP images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WebpPreset {
    #[default]
    Default,
    Photo,
    Picture,
    Drawing,
    Icon,
    Text,
}

pub static WEBP_PRESETS: [(&str, WebpPreset); 6] = [
    ("default", WebpPreset::Default),
    ("photo", WebpPreset::Photo),
    ("picture", WebpPreset::Picture),
    ("drawing", WebpPreset::Drawing),
    ("icon", WebpPreset::Icon),
    ("text", WebpPreset::Text),
];

impl WebpPreset {
    pub(crate) fn as_raw(self) -> ffi::VipsForeignWebpPreset {
        match self {
            WebpPreset::Default => ffi::VIPS_FOREIGN_WEBP_PRESET_DEFAULT,
            WebpPreset::Photo => ffi::VIPS_FOREIGN_WEBP_PRESET_PHOTO,
            WebpPreset::Picture => ffi::VIPS_FOREIGN_WEBP_PRESET_PICTURE,
            WebpPreset::Drawing => ffi::VIPS_FOREIGN_WEBP_PRESET_DRAWING,
            WebpPreset::Icon => ffi::VIPS_FOREIGN_WEBP_PRESET_ICON,
            WebpPreset::Text => ffi::VIPS_FOREIGN_WEBP_PRESET_TEXT,
        }
    }
}

impl fmt::Display for WebpPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(env::enum_name(&WEBP_PRESETS, self, "unknown"))
    }
}
