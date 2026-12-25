//! Port of the Go `imagetype` package.
//!
//! Go registers the types in a runtime registry; the set is fixed, so here
//! it is an enum with a static descriptor per type. The detectors are a fixed
//! table as well.

use std::fmt;

mod detect;
mod errors;
mod raw;

pub use detect::{detect, is_svg, is_tiff};
pub use errors::{TypeDetectionError, UnknownFormatError};
pub use raw::is_raw_ext_or_mime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Type {
    #[default]
    Unknown = 0,
    Jpeg,
    Jxl,
    Png,
    Webp,
    Gif,
    Ico,
    Svg,
    Heic,
    Avif,
    Bmp,
    Tiff,
}

#[derive(Debug)]
pub struct TypeDesc {
    pub name: &'static str,
    pub ext: &'static str,
    pub mime: &'static str,
    pub is_vector: bool,
    pub supports_alpha: bool,
    pub supports_colour_profile: bool,
    pub supports_quality: bool,
    pub supports_animation_load: bool,
    pub supports_animation_save: bool,
    pub supports_thumbnail: bool,
    pub supports_hdr: bool,
}

const fn desc(
    name: &'static str,
    ext: &'static str,
    mime: &'static str,
    flags: [bool; 8],
) -> TypeDesc {
    TypeDesc {
        name,
        ext,
        mime,
        is_vector: flags[0],
        supports_alpha: flags[1],
        supports_colour_profile: flags[2],
        supports_quality: flags[3],
        supports_animation_load: flags[4],
        supports_animation_save: flags[5],
        supports_thumbnail: flags[6],
        supports_hdr: flags[7],
    }
}

const Y: bool = true;
const N: bool = false;

// Flags: vector, alpha, colour profile, quality, animation load,
// animation save, thumbnail, HDR.
static JPEG: TypeDesc = desc("jpeg", ".jpg", "image/jpeg", [N, N, Y, Y, N, N, N, N]);
static JXL: TypeDesc = desc("jxl", ".jxl", "image/jxl", [N, Y, Y, Y, Y, N, N, Y]);
static PNG: TypeDesc = desc("png", ".png", "image/png", [N, Y, Y, N, N, N, N, Y]);
static WEBP: TypeDesc = desc("webp", ".webp", "image/webp", [N, Y, Y, Y, Y, Y, N, N]);
static GIF: TypeDesc = desc("gif", ".gif", "image/gif", [N, Y, N, N, Y, Y, N, N]);
static ICO: TypeDesc = desc("ico", ".ico", "image/x-icon", [N, Y, N, N, N, N, N, N]);
static SVG: TypeDesc = desc("svg", ".svg", "image/svg+xml", [Y, Y, N, N, N, N, N, N]);
static HEIC: TypeDesc = desc("heic", ".heic", "image/heif", [N, Y, Y, Y, N, N, Y, N]);
static AVIF: TypeDesc = desc("avif", ".avif", "image/avif", [N, Y, Y, Y, N, N, Y, Y]);
static BMP: TypeDesc = desc("bmp", ".bmp", "image/bmp", [N, Y, N, N, N, N, N, N]);
static TIFF: TypeDesc = desc("tiff", ".tiff", "image/tiff", [N, Y, Y, Y, N, N, N, Y]);

impl Type {
    /// Every type except [`Type::Unknown`], in registration order.
    pub const ALL: [Type; 11] = [
        Type::Jpeg,
        Type::Jxl,
        Type::Png,
        Type::Webp,
        Type::Gif,
        Type::Ico,
        Type::Svg,
        Type::Heic,
        Type::Avif,
        Type::Bmp,
        Type::Tiff,
    ];

    /// Go `GetTypeDesc`: `None` for [`Type::Unknown`].
    pub fn desc(self) -> Option<&'static TypeDesc> {
        Some(match self {
            Type::Unknown => return None,
            Type::Jpeg => &JPEG,
            Type::Jxl => &JXL,
            Type::Png => &PNG,
            Type::Webp => &WEBP,
            Type::Gif => &GIF,
            Type::Ico => &ICO,
            Type::Svg => &SVG,
            Type::Heic => &HEIC,
            Type::Avif => &AVIF,
            Type::Bmp => &BMP,
            Type::Tiff => &TIFF,
        })
    }

    /// Go `GetTypeByName`: the type name, plus the `jpg` alias of JPEG.
    pub fn from_name(name: &str) -> Option<Type> {
        if name == "jpg" {
            return Some(Type::Jpeg);
        }
        Type::ALL
            .into_iter()
            .find(|t| t.desc().is_some_and(|d| d.name == name))
    }

    /// Go `Type.String`: empty for [`Type::Unknown`].
    pub fn as_str(self) -> &'static str {
        self.desc().map_or("", |d| d.name)
    }

    pub fn mime(self) -> &'static str {
        self.desc().map_or("application/octet-stream", |d| d.mime)
    }

    pub fn ext(self) -> &'static str {
        self.desc().map_or("", |d| d.ext)
    }

    pub fn is_vector(self) -> bool {
        self.desc().is_some_and(|d| d.is_vector)
    }

    /// Unlike the other flags, alpha support is assumed for an unknown type.
    pub fn supports_alpha(self) -> bool {
        self.desc().is_none_or(|d| d.supports_alpha)
    }

    pub fn supports_animation_load(self) -> bool {
        self.desc().is_some_and(|d| d.supports_animation_load)
    }

    pub fn supports_animation_save(self) -> bool {
        self.desc().is_some_and(|d| d.supports_animation_save)
    }

    pub fn supports_colour_profile(self) -> bool {
        self.desc().is_some_and(|d| d.supports_colour_profile)
    }

    pub fn supports_quality(self) -> bool {
        self.desc().is_some_and(|d| d.supports_quality)
    }

    pub fn supports_thumbnail(self) -> bool {
        self.desc().is_some_and(|d| d.supports_thumbnail)
    }

    pub fn supports_hdr(self) -> bool {
        self.desc().is_some_and(|d| d.supports_hdr)
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_is_the_zero_value_without_descriptor() {
        assert_eq!(Type::default(), Type::Unknown);
        assert_eq!(Type::Unknown as u8, 0);
        assert!(Type::Unknown.desc().is_none());
        assert_eq!(Type::Unknown.as_str(), "");
        assert_eq!(Type::Unknown.ext(), "");
        assert_eq!(Type::Unknown.mime(), "application/octet-stream");
        assert!(Type::Unknown.supports_alpha());
        assert!(!Type::Unknown.supports_quality());
    }

    #[test]
    fn default_types_registered() {
        for t in Type::ALL {
            let desc = t.desc().unwrap();
            assert!(!desc.name.is_empty());
            assert!(!desc.ext.is_empty());
            assert_ne!(desc.mime, "application/octet-stream");
        }
    }

    #[test]
    fn type_properties() {
        // Vector, alpha, colour profile, quality, animation load, animation
        // save, thumbnail.
        let tests = [
            (Type::Jpeg, [N, N, Y, Y, N, N, N]),
            (Type::Png, [N, Y, Y, N, N, N, N]),
            (Type::Webp, [N, Y, Y, Y, Y, Y, N]),
            (Type::Svg, [Y, Y, N, N, N, N, N]),
            (Type::Gif, [N, Y, N, N, Y, Y, N]),
            (Type::Heic, [N, Y, Y, Y, N, N, Y]),
            (Type::Avif, [N, Y, Y, Y, N, N, Y]),
        ];

        for (t, want) in tests {
            let got = [
                t.is_vector(),
                t.supports_alpha(),
                t.supports_colour_profile(),
                t.supports_quality(),
                t.supports_animation_load(),
                t.supports_animation_save(),
                t.supports_thumbnail(),
            ];
            assert_eq!(got, want, "{t}");
        }
    }

    #[test]
    fn descriptors_match_the_go_definitions() {
        assert_eq!(Type::Jpeg.as_str(), "jpeg");
        assert_eq!(Type::Jpeg.ext(), ".jpg");
        assert_eq!(Type::Jpeg.mime(), "image/jpeg");
        assert!(!Type::Jpeg.supports_alpha());
        assert!(Type::Jpeg.supports_quality());

        assert_eq!(Type::Heic.mime(), "image/heif");
        assert!(Type::Heic.supports_thumbnail());
        assert!(!Type::Heic.supports_hdr());

        assert!(Type::Svg.is_vector());
        assert!(Type::Gif.supports_animation_save());
        assert!(Type::Jxl.supports_animation_load());
        assert!(!Type::Jxl.supports_animation_save());
        assert!(Type::Avif.supports_hdr());
        assert_eq!(Type::Tiff.ext(), ".tiff");
    }

    #[test]
    fn from_name_resolves_names_and_the_jpg_alias() {
        for t in Type::ALL {
            assert_eq!(Type::from_name(t.as_str()), Some(t));
        }
        assert_eq!(Type::from_name("jpg"), Some(Type::Jpeg));
        assert_eq!(Type::from_name("tif"), None);
        assert_eq!(Type::from_name(""), None);
    }

    #[test]
    fn discriminants_follow_registration_order() {
        for (i, t) in Type::ALL.into_iter().enumerate() {
            assert_eq!(t as usize, i + 1);
        }
    }
}
