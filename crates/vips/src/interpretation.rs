use crate::ffi;

/// A colourspace interpretation. Not an enum: libvips has more values than the
/// ones named here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Interpretation(pub(crate) ffi::VipsInterpretation);

impl Interpretation {
    pub const MULTI_BAND: Self = Self(ffi::VIPS_INTERPRETATION_MULTIBAND);
    pub const BW: Self = Self(ffi::VIPS_INTERPRETATION_B_W);
    pub const CMYK: Self = Self(ffi::VIPS_INTERPRETATION_CMYK);
    pub const RGB: Self = Self(ffi::VIPS_INTERPRETATION_RGB);
    pub const SRGB: Self = Self(ffi::VIPS_INTERPRETATION_sRGB);
    pub const RGB16: Self = Self(ffi::VIPS_INTERPRETATION_RGB16);
    pub const GREY16: Self = Self(ffi::VIPS_INTERPRETATION_GREY16);
    pub const SC_RGB: Self = Self(ffi::VIPS_INTERPRETATION_scRGB);
}
