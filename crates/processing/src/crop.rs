use std::mem::swap;

use imgproxy_base::errctx::Result;
use imgproxy_base::imath;
use imgproxy_vips::Image;

use crate::calc_position::calc_position;
use crate::gravity::GravityOptions;
use crate::pipeline::Context;
use crate::{GravityType, Processor};

fn crop_image(
    img: &mut Image,
    crop_width: i64,
    crop_height: i64,
    gravity: &GravityOptions,
    offset_scale: f64,
) -> Result<()> {
    if crop_width == 0 && crop_height == 0 {
        return Ok(());
    }

    let (img_width, img_height) = (img.width(), img.height());

    let crop_width = imath::min_non_zero(crop_width, img_width);
    let crop_height = imath::min_non_zero(crop_height, img_height);

    if crop_width >= img_width && crop_height >= img_height {
        return Ok(());
    }

    if gravity.gravity_type == GravityType::Smart {
        img.copy_memory()?;
        return img.smart_crop(crop_width, crop_height);
    }

    let (left, top) = calc_position(
        img_width,
        img_height,
        crop_width,
        crop_height,
        gravity,
        offset_scale,
        false,
    );
    img.crop(left, top, crop_width, crop_height)
}

impl Processor {
    pub(crate) fn crop(&self, c: &mut Context<'_>) -> Result<()> {
        let (mut width, mut height) = (c.crop_width, c.crop_height);
        let rotate_angle = c.po.rotate();
        let flip_x = c.po.flip_horizontal();
        let flip_y = c.po.flip_vertical();

        // Since we crop before rotating and flipping, we need to adjust the
        // gravity options accordingly. After rotation and flipping, we'll get
        // the same result as if we cropped with the original gravity options
        // after rotation and flipping.
        //
        // During rotation/flipping, we first apply the EXIF orientation, then
        // the user-specified operations. So here we apply the adjustments in
        // the reverse order.
        let mut gravity = c.crop_gravity;
        gravity.rotate_and_flip(rotate_angle, flip_x, flip_y);
        gravity.rotate_and_flip(c.angle, c.flip, false);

        // If the final image is rotated by 90 or 270 degrees, we need to swap
        // width and height for cropping. After rotation, we'll get the
        // originally intended dimensions.
        if (c.angle + rotate_angle) % 180 == 90 {
            swap(&mut width, &mut height);
        }

        // Since we crop before scaling, we shouldn't consider DPR.
        crop_image(c.img, width, height, &gravity, 1.0)
    }

    pub(crate) fn crop_to_result(&self, c: &mut Context<'_>) -> Result<()> {
        let gravity = c.po.gravity();
        crop_image(
            c.img,
            c.result_crop_width,
            c.result_crop_height,
            &gravity,
            c.dpr_scale,
        )
    }
}
