use imgproxy_base::errctx::Result;
use imgproxy_base::imath;
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::Type;
use imgproxy_vips::Image;

use crate::load::{load, load_thumbnail};
use crate::pipeline::Context;
use crate::prepare::extract_geometry;
use crate::{GravityType, Processor};

fn calc_jpeg_shrink(shrink: f64) -> f64 {
    if shrink >= 8.0 {
        8.0
    } else if shrink >= 4.0 {
        4.0
    } else if shrink >= 2.0 {
        2.0
    } else {
        1.0
    }
}

impl Processor {
    fn can_scale_on_load(&self, img_data: &ImageData, shrink: f64) -> bool {
        if shrink == 1.0 {
            return false;
        }

        let format = img_data.format();

        if format.is_vector() {
            return true;
        }

        if self.config.disable_shrink_on_load || shrink <= 1.0 {
            return false;
        }

        matches!(format, Type::Jpeg | Type::Webp) || format.supports_thumbnail()
    }

    pub(crate) fn scale_on_load(&self, c: &mut Context<'_>) -> Result<()> {
        let Some(img_data) = c.img_data else {
            return Ok(());
        };
        let format = img_data.format();

        // We calculate the preshrink based on the image dimensions that we
        // would get with the current scales. We can't just use the scales,
        // since this may lead to overshrinking when only one target dimension
        // is set.
        let wshrink = c.src_width as f64 / imath::scale(c.src_width, c.wscale) as f64;
        let hshrink = c.src_height as f64 / imath::scale(c.src_height, c.hscale) as f64;
        let mut preshrink = imath::min_f64(wshrink, hshrink);

        // The `vector_guard_scale` step might have set the base shrink in case
        // the image is too large.
        if format.is_vector() {
            preshrink *= c.vector_base_shrink;
        }

        if !self.can_scale_on_load(img_data, preshrink) {
            return Ok(());
        }

        let mut new_img = Image::new();

        let use_thumbnail = format.supports_thumbnail();

        if use_thumbnail {
            if let Err(error) = load_thumbnail(&mut new_img, img_data) {
                tracing::debug!(%error, "Can't load thumbnail: %s");
                return Ok(());
            }
        } else {
            // JPEG shrink-on-load must be 1, 2, 4 or 8. For other formats, we
            // can pass any float value.
            if format == Type::Jpeg {
                preshrink = calc_jpeg_shrink(preshrink);
            }

            if preshrink == 1.0 {
                return Ok(());
            }

            load(&mut new_img, img_data, preshrink, 0, 1)?;
        }

        let new = extract_geometry(&new_img, c.po.rotate(), c.po.auto_rotate());

        // The actual preshrink values.
        let wpreshrink = c.src_width as f64 / new.width as f64;
        let hpreshrink = c.src_height as f64 / new.height as f64;

        // If the thumbnail is not smaller than the original image or if it is
        // shrunk too much, we better keep the original image.
        if use_thumbnail
            && (imath::min_f64(wpreshrink, hpreshrink) <= 1.0
                || imath::max_f64(wpreshrink, hpreshrink) > preshrink)
        {
            return Ok(());
        }

        c.img.swap(&mut new_img);
        c.angle = new.angle;
        c.flip = new.flip;

        c.wscale *= wpreshrink;
        c.hscale *= hpreshrink;

        // If the preshrink is exact, it's better to set the scale to 1.0 to
        // prevent additional scaling passes.
        if new.width == imath::scale(new.width, c.wscale) {
            c.wscale = 1.0;
        }
        if new.height == imath::scale(new.height, c.hscale) {
            c.hscale = 1.0;
        }

        // We should crop before scaling, but we scaled the image on load, so we
        // need to adjust the crop options.
        if c.crop_width > 0 {
            c.crop_width = imath::shrink(c.crop_width, wpreshrink).max(1);
        }
        if c.crop_height > 0 {
            c.crop_height = imath::shrink(c.crop_height, hpreshrink).max(1);
        }

        // Focus point offsets are always relative. For other gravity types, we
        // need to adjust only absolute offsets (>= 1.0 or <= -1.0). We round
        // them to prevent turning them to relative (ex: 1.0 => 0.5).
        if c.crop_gravity.gravity_type != GravityType::FocusPoint {
            if c.crop_gravity.x.abs() >= 1.0 {
                c.crop_gravity.x = (c.crop_gravity.x / wpreshrink).round_ties_even();
            }
            if c.crop_gravity.y.abs() >= 1.0 {
                c.crop_gravity.y = (c.crop_gravity.y / hpreshrink).round_ties_even();
            }
        }

        Ok(())
    }
}
