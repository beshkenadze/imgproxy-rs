use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::load::load;
use crate::pipeline::Context;

impl Processor {
    /// Downscales a vector image to the maximum allowed resolution if
    /// necessary.
    pub(crate) fn vector_guard_scale(&self, c: &mut Context<'_>) -> Result<()> {
        let Some(img_data) = c.img_data.filter(|d| d.format().is_vector()) else {
            return Ok(());
        };

        let max_src_res = c.po.max_src_resolution();
        let resolution = c.img.width() * c.img.height();

        if resolution > max_src_res {
            let shrink = (resolution as f64 / max_src_res as f64).sqrt();
            c.vector_base_shrink = shrink;

            load(c.img, img_data, shrink, 0, 1)?;
        }

        c.calc_params();

        Ok(())
    }
}
