use imgproxy_base::errctx::Result;
use imgproxy_base::imath;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn padding(&self, c: &mut Context<'_>) -> Result<()> {
        if !c.po.padding_enabled() {
            return Ok(());
        }

        let top = imath::scale_to_even(c.po.padding_top(), c.dpr_scale);
        let right = imath::scale_to_even(c.po.padding_right(), c.dpr_scale);
        let bottom = imath::scale_to_even(c.po.padding_bottom(), c.dpr_scale);
        let left = imath::scale_to_even(c.po.padding_left(), c.dpr_scale);

        c.img.embed(
            c.img.width() + left + right,
            c.img.height() + top + bottom,
            left,
            top,
        )
    }
}
