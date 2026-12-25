use imgproxy_base::errctx::Result;
use imgproxy_base::imath;
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::Type;
use imgproxy_options::{Options, keys};
use imgproxy_server as server;
use imgproxy_vips::Image;

use crate::pipeline::check_timeout;

pub(crate) fn save(img: &Image, format: Type, quality: i64) -> Result<ImageData> {
    let encoded = img.save(format, quality)?;
    Ok(ImageData::from_owner_with_format(format, encoded))
}

/// Tries to fit the saved image into `target` bytes by lowering the quality.
/// Returns the data that fits, or the best effort if that is not possible.
pub(crate) fn save_to_fit_bytes(
    ctx: &server::Context,
    img: &mut Image,
    format: Type,
    start_quality: i64,
    target: i64,
    o: &Options,
) -> Result<ImageData> {
    let mut quality = start_quality;

    // We will probably save the image multiple times, so we need to process its
    // pixels to ensure that it is in random access mode.
    img.copy_memory()?;

    loop {
        // The previous attempts might have taken too much time.
        check_timeout(ctx)?;

        o.set(keys::QUALITY, quality);

        let imgdata = save(img, format, quality)?;
        let size = imgdata.size()?;

        if size <= target || quality <= 10 {
            return Ok(imgdata);
        }

        // Tune quality for the next attempt based on how much we exceed the
        // limit.
        let delta = size as f64 / target as f64;
        let new_quality = if delta > 3.0 {
            imath::scale(quality, 0.25)
        } else if delta > 1.5 {
            imath::scale(quality, 0.5)
        } else {
            imath::scale(quality, 0.75)
        };

        // Ensure that quality is always lowered, even if the scaling doesn't
        // change it due to rounding, and that it doesn't go below the minimum.
        quality = new_quality.min(quality - 1).max(1);
    }
}
