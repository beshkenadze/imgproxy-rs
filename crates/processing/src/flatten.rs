use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn flatten(&self, c: &mut Context<'_>) -> Result<()> {
        if !c.po.should_flatten() && c.po.format().supports_alpha() {
            return Ok(());
        }

        c.img.flatten(c.po.background())
    }
}
