use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn trim(&self, c: &mut Context<'_>) -> Result<()> {
        if !c.po.trim_enabled() {
            return Ok(());
        }

        // We need to import the color profile before trim.
        self.colorspace_to_processing(c)?;

        c.img.trim(
            c.po.trim_threshold(),
            c.po.trim_smart(),
            c.po.trim_color(),
            c.po.trim_equal_hor(),
            c.po.trim_equal_ver(),
        )?;
        c.img.copy_memory()?;

        c.img_data = None;
        c.calc_params();

        Ok(())
    }
}
