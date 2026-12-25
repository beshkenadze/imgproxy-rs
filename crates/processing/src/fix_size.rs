use imgproxy_base::errctx::Result;
use imgproxy_base::imath;
use imgproxy_imagetype::Type;
use imgproxy_vips::{Image, gif_resolution_limit};

use crate::Processor;
use crate::pipeline::Context;

// https://chromium.googlesource.com/webm/libwebp/+/refs/heads/master/src/webp/encode.h#529
const WEBP_MAX_DIMENSION: i64 = 16383;
const HEIF_MAX_DIMENSION: i64 = 16384;
const GIF_MAX_DIMENSION: i64 = 65535;
const ICO_MAX_DIMENSION: i64 = 256;

fn dimension_shrink(img: &Image, limit: i64) -> f64 {
    img.width().max(img.height()) as f64 / limit as f64
}

fn fix_dimensions(img: &mut Image, format: &str, limit: i64) -> Result<()> {
    let shrink = dimension_shrink(img, limit);

    if shrink <= 1.0 {
        return Ok(());
    }

    let scale = 1.0 / shrink;
    img.resize(scale, scale)?;

    tracing::warn!(
        "{format} dimension size is limited to {limit}. The image is rescaled to {}x{}",
        img.width(),
        img.height(),
    );

    Ok(())
}

fn fix_gif_size(img: &mut Image) -> Result<()> {
    let max_resolution = gif_resolution_limit();
    let res_shrink = (img.width() * img.height()) as f64 / max_resolution as f64;
    let shrink = imath::max_f64(res_shrink, dimension_shrink(img, GIF_MAX_DIMENSION));

    if shrink <= 1.0 {
        return Ok(());
    }

    let scale = (1.0 / shrink).sqrt();
    img.resize(scale, scale)?;

    tracing::warn!(
        "GIF resolution is limited to {max_resolution} and dimension size is limited to \
         {GIF_MAX_DIMENSION}. The image is rescaled to {}x{}",
        img.width(),
        img.height(),
    );

    Ok(())
}

impl Processor {
    pub(crate) fn fix_size(&self, c: &mut Context<'_>) -> Result<()> {
        match c.po.format() {
            Type::Webp => fix_dimensions(c.img, "WebP", WEBP_MAX_DIMENSION),
            Type::Avif | Type::Heic => fix_dimensions(c.img, "AVIF/HEIC", HEIF_MAX_DIMENSION),
            Type::Gif => fix_gif_size(c.img),
            Type::Ico => fix_dimensions(c.img, "ICO", ICO_MAX_DIMENSION),
            _ => Ok(()),
        }
    }
}
