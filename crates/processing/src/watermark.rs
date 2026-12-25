use imgproxy_base::errctx::Result;
use imgproxy_base::imath;
use imgproxy_imagedata::ImageData;
use imgproxy_options::{Options, keys};
use imgproxy_server as server;
use imgproxy_vips::Image;

use crate::calc_position::calc_position;
use crate::gravity::GravityOptions;
use crate::load::load;
use crate::options::ProcessingOptions;
use crate::pipeline::{Context, Pipeline};
use crate::{GravityType, Processor, ResizeType};

/// Applied to the watermark image.
const WATERMARK_PIPELINE: Pipeline = Pipeline(&[
    Processor::vector_guard_scale,
    Processor::scale_on_load,
    Processor::colorspace_to_processing,
    Processor::scale,
    Processor::rotate_and_flip,
    Processor::padding,
]);

impl Processor {
    #[allow(clippy::too_many_arguments)]
    fn prepare_watermark(
        &self,
        ctx: &server::Context,
        wm: &mut Image,
        wm_data: &ImageData,
        po: &ProcessingOptions<'_>,
        img_width: i64,
        img_height: i64,
        offset_scale: f64,
    ) -> Result<()> {
        load(wm, wm_data, 1.0, 0, 1)?;

        self.check_image_size(wm, wm_data.format(), po)?;

        let wm_po = self.new_processing_options(&Options::new());
        wm_po.set(keys::RESIZING_TYPE, ResizeType::Fit);
        wm_po.set(keys::DPR, 1.0);
        wm_po.set(keys::ENLARGE, true);
        wm_po.set(keys::FORMAT, wm_data.format());

        let scale = po.watermark_scale();
        if scale > 0.0 {
            wm_po.set(keys::WIDTH, imath::scale_to_even(img_width, scale).max(1));
            wm_po.set(keys::HEIGHT, imath::scale_to_even(img_height, scale).max(1));
        }

        let should_replicate = po.watermark_position() == GravityType::Replicate;

        if should_replicate {
            let pad = |size, offset: f64| {
                if offset.abs() >= 1.0 {
                    imath::round_to_even(offset * offset_scale)
                } else {
                    imath::scale_to_even(size, offset)
                }
            };
            let pad_x = pad(img_width, po.watermark_x_offset());
            let pad_y = pad(img_height, po.watermark_y_offset());

            wm_po.set(keys::PADDING_LEFT, pad_x / 2);
            wm_po.set(keys::PADDING_RIGHT, pad_x - pad_x / 2);
            wm_po.set(keys::PADDING_TOP, pad_y / 2);
            wm_po.set(keys::PADDING_BOTTOM, pad_y - pad_y / 2);
        }

        WATERMARK_PIPELINE.run(self, ctx, wm, &wm_po, Some(wm_data))?;

        // The image must be in memory: the watermark data is gone before the
        // pixels of the result are computed.
        wm.copy_memory()?;

        if should_replicate {
            wm.replicate(img_width, img_height, true)?;
        }

        // We don't want any headers to be copied from the watermark to the
        // image.
        wm.strip_all()
    }

    /// `processing.rs` calls it for animated images.
    pub(crate) fn apply_watermark(
        &self,
        ctx: &server::Context,
        img: &mut Image,
        po: &ProcessingOptions<'_>,
        offset_scale: f64,
        frames_count: i64,
    ) -> Result<()> {
        let Some(provider) = &self.watermark_provider else {
            return Ok(());
        };

        let (wm_data, _) = provider.get(po)?;

        let mut wm = Image::new();

        let width = img.width();
        let height = img.height();
        let frame_height = height / frames_count;

        self.prepare_watermark(
            ctx,
            &mut wm,
            &wm_data,
            po,
            width,
            frame_height,
            offset_scale,
        )?;

        let opacity = po.watermark_opacity() * self.config.watermark_opacity;

        let position = po.watermark_position();
        let should_replicate = position == GravityType::Replicate;

        // If we replicated the watermark and need to apply it to an animated
        // image, it is faster to replicate the watermark to all the image and
        // apply it single-pass.
        if should_replicate && frames_count > 1 {
            wm.replicate(width, height, false)?;

            return img.apply_watermark(&wm, 0, 0, opacity);
        }

        let (mut left, mut top) = (0, 0);
        let wm_width = wm.width();
        let wm_height = wm.height();

        if !should_replicate {
            let gravity = GravityOptions {
                gravity_type: position,
                x: po.watermark_x_offset(),
                y: po.watermark_y_offset(),
            };
            (left, top) = calc_position(
                width,
                frame_height,
                wm_width,
                wm_height,
                &gravity,
                offset_scale,
                true,
            );
        }

        if left >= width || top >= height || -left >= wm_width || -top >= wm_height {
            // The watermark is completely outside the image.
            return Ok(());
        }

        // If the watermark is partially outside the image, it may partially be
        // visible on the next frame. We need to crop it vertically. We don't
        // care about horizontal overlap, as frames are stacked vertically.
        if frames_count > 1 {
            let mut crop_top = 0;
            let mut crop_height = wm_height;

            if top < 0 {
                crop_top = -top;
                crop_height -= crop_top;
                top = 0;
            }

            if top + crop_height > frame_height {
                crop_height = frame_height - top;
            }

            if crop_top > 0 || crop_height < wm_height {
                wm.crop(0, crop_top, wm_width, crop_height)?;
            }
        }

        for _ in 0..frames_count {
            img.apply_watermark(&wm, left, top, opacity)?;
            top += frame_height;
        }

        Ok(())
    }

    pub(crate) fn watermark(&self, c: &mut Context<'_>) -> Result<()> {
        if self.watermark_provider.is_none() || c.po.watermark_opacity() == 0.0 {
            return Ok(());
        }

        self.apply_watermark(c.ctx, c.img, &c.po, c.dpr_scale, 1)
    }
}
