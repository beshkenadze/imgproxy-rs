use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn rotate_and_flip(&self, c: &mut Context<'_>) -> Result<()> {
        let rotate_angle = c.po.rotate();
        let flip_x = c.po.flip_horizontal();
        let flip_y = c.po.flip_vertical();

        let should_rotate = c.angle % 360 != 0 || rotate_angle % 360 != 0;
        let should_flip = c.flip || flip_x || flip_y;

        if !should_rotate && !should_flip {
            return Ok(());
        }

        // We need the image in random access mode, so we copy it to memory.
        c.img.copy_memory()?;

        // The EXIF orientation.
        c.img.rotate(c.angle)?;
        c.img.flip(c.flip, false)?;

        // The user-specified options.
        c.img.rotate(rotate_angle)?;
        c.img.flip(flip_x, flip_y)
    }
}
