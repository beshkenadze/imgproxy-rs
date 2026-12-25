use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn apply_filters(&self, c: &mut Context<'_>) -> Result<()> {
        let blur = c.po.blur();
        let sharpen = c.po.sharpen();
        let pixelate = c.po.pixelate();

        if blur == 0.0 && sharpen == 0.0 && pixelate <= 1 {
            return Ok(());
        }

        c.img.copy_memory()?;
        c.img.rgb_colourspace()?;
        c.img.apply_filters(blur, sharpen, pixelate)?;
        c.img.copy_memory()
    }
}
