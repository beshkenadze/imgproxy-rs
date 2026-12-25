use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::calc_position::calc_position;
use crate::gravity::GravityOptions;
use crate::pipeline::Context;

fn extend_image(
    c: &mut Context<'_>,
    mut width: i64,
    mut height: i64,
    gravity: &GravityOptions,
) -> Result<()> {
    let img_width = c.img.width();
    let img_height = c.img.height();

    if width <= img_width && height <= img_height {
        return Ok(());
    }

    if width <= 0 {
        width = img_width;
    }
    if height <= 0 {
        height = img_height;
    }

    let (off_x, off_y) = calc_position(
        width,
        height,
        img_width,
        img_height,
        gravity,
        c.dpr_scale,
        false,
    );
    c.img.embed(width, height, off_x, off_y)
}

impl Processor {
    pub(crate) fn extend(&self, c: &mut Context<'_>) -> Result<()> {
        if !c.po.extend_enabled() {
            return Ok(());
        }

        let gravity = c.po.extend_gravity();
        extend_image(c, c.target_width, c.target_height, &gravity)
    }

    pub(crate) fn extend_aspect_ratio(&self, c: &mut Context<'_>) -> Result<()> {
        if !c.po.extend_aspect_ratio_enabled() {
            return Ok(());
        }

        let (width, height) = (c.extend_aspect_ratio_width, c.extend_aspect_ratio_height);
        if width == 0 || height == 0 {
            return Ok(());
        }

        let gravity = c.po.extend_aspect_ratio_gravity();
        extend_image(c, width, height, &gravity)
    }
}
