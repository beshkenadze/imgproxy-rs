use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn colorspace_to_result(&self, c: &mut Context<'_>) -> Result<()> {
        let keep_profile = !c.po.strip_color_profile() && c.po.format().supports_colour_profile();
        let profile_imported = c.img.colour_profile_imported();

        // vips 8.15+ tends to lose the colour profile during some color
        // conversions. We probably have a backup of it.
        c.img.restore_colour_profile();

        // If we imported ICC but don't want to keep it, we can just remove it
        // without transforming, because the image is already in a standard
        // color space.
        // If we didn't import ICC but want to keep it, we can just keep it
        // without exporting, because the image is still in the ICC's color
        // space.
        match (keep_profile, profile_imported) {
            (true, true) => c.img.export_colour_profile(),
            // Transform to sRGB/sGray for maximum compatibility.
            (false, false) => c.img.transform_colour_profile_to_standard(),
            _ => {}
        }

        if !keep_profile {
            c.img.remove_colour_profile();
        }

        Ok(())
    }
}
