use imgproxy_base::errctx::Result;
use imgproxy_vips::{Image, Interpretation};

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn colorspace_to_processing(&self, c: &mut Context<'_>) -> Result<()> {
        c.img.rad2float()?;

        let supports_hdr = c.po.format().supports_hdr() && c.po.preserve_hdr();
        let colorspace = guess_target_colorspace(c.img, supports_hdr);

        if c.img.is_linear() {
            // If we keep its ICC, we'll get wrong colors after converting it to
            // the target colorspace (we never convert back to linear).
            c.img.remove_colour_profile();
        } else {
            // vips 8.15+ tends to lose the colour profile during some color
            // conversions, so we need to backup it before the conversion and
            // restore it later.
            c.img.backup_colour_profile();

            if should_import_icc(c.img) {
                c.img.import_colour_profile();
            }
        }

        c.img.colorspace(colorspace)
    }
}

/// Returns the colorspace to which the image should be saved. A 16-bit one is
/// preferred if the target format supports it.
fn guess_target_colorspace(img: &Image, supports_16_bit: bool) -> Interpretation {
    let interpretation = img.guess_interpretation();

    match interpretation {
        Interpretation::RGB | Interpretation::SRGB | Interpretation::BW => interpretation,

        Interpretation::RGB16 | Interpretation::GREY16 if supports_16_bit => interpretation,
        Interpretation::RGB16 => Interpretation::SRGB,
        Interpretation::GREY16 => Interpretation::BW,

        Interpretation::CMYK => Interpretation::SRGB,

        // Best effort: RGB can be produced from any colorspace.
        _ if supports_16_bit => Interpretation::RGB16,
        _ => Interpretation::SRGB,
    }
}

/// RGB and grayscale images need no ICC import, since all our operations are
/// designed to work in these colorspaces and we don't want to mess with them.
fn should_import_icc(img: &Image) -> bool {
    !matches!(
        img.guess_interpretation(),
        Interpretation::RGB
            | Interpretation::SRGB
            | Interpretation::RGB16
            | Interpretation::SC_RGB
            | Interpretation::GREY16
            | Interpretation::BW
    )
}
