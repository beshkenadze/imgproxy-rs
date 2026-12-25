use imgproxy_base::errctx::Result;
use imgproxy_imagedata::ImageData;
use imgproxy_imagetype::Type;
use imgproxy_options::Options;
use imgproxy_server as server;
use imgproxy_vips::{self as vips, CleanupGuard, Image};

use crate::Processor;
use crate::errors::new_save_format_error;
use crate::load::{load, load_thumbnail};
use crate::options::ProcessingOptions;
use crate::pipeline::{Pipeline, check_timeout};
use crate::save_fit_bytes::{save, save_to_fit_bytes};

/// Applied to each image frame.
const MAIN_PIPELINE: Pipeline = Pipeline(&[
    Processor::vector_guard_scale,
    Processor::trim,
    Processor::scale_on_load,
    Processor::colorspace_to_processing,
    Processor::crop,
    Processor::scale,
    Processor::rotate_and_flip,
    Processor::crop_to_result,
    Processor::apply_filters,
    Processor::extend,
    Processor::extend_aspect_ratio,
    Processor::padding,
    Processor::fix_size,
    Processor::flatten,
    Processor::watermark,
]);

/// Applied before the image is saved.
const FINALIZE_PIPELINE: Pipeline =
    Pipeline(&[Processor::colorspace_to_result, Processor::strip_metadata]);

/// Go `processing.Result`.
#[derive(Debug)]
pub struct ProcessingResult {
    pub out_data: ImageData,
    pub origin_width: i64,
    pub origin_height: i64,
    pub result_width: i64,
    pub result_height: i64,
}

struct ImageSize {
    width: i64,
    height: i64,
    frames: i64,
}

impl Processor {
    /// Processes the image and returns the result with its dimensions. It may
    /// change `o`, as in Go: the format is always set.
    ///
    /// Synchronous from start to finish: Go pins the OS thread for the whole
    /// call. Call it inside one `tokio::task::spawn_blocking` closure.
    pub fn process_image(
        &self,
        ctx: &server::Context,
        imgdata: &ImageData,
        o: &Options,
    ) -> Result<ProcessingResult> {
        // Declared before the image, so that the image is dropped first.
        let _cleanup = CleanupGuard::new();
        let mut img = Image::new();

        let po = self.new_processing_options(o);

        // Load a single page/frame of the image so we can analyze it and
        // decide how to process it further.
        let thumbnail_loaded = initial_load_image(&mut img, imgdata, po.enforce_thumbnail())?;

        if self.should_skip_standard_processing(imgdata.format(), &po) {
            return self.skip_standard_processing(&img, imgdata, &po);
        }

        // If the limit is 1, we never process as animated since we can only
        // process a single frame.
        let animated = po.max_animation_frames() > 1 && img.is_animated();

        // Also stores the format in the options.
        let out_format = self.determine_output_format(&img, imgdata, &po, animated)?;

        // Now, as we know the output format, we know for sure if the image
        // should be processed as animated.
        let animated = animated && out_format.supports_animation_save();

        // Don't reload if we initially loaded a thumbnail.
        if !thumbnail_loaded {
            reload_image_for_processing(&mut img, imgdata, &po, animated)?;
        }

        let (origin_width, origin_height) = self.check_image_size(&img, imgdata.format(), &po)?;

        if animated {
            self.transform_animated(ctx, &mut img, &po)?;
        } else {
            MAIN_PIPELINE.run(self, ctx, &mut img, &po, Some(imgdata))?;
        }

        FINALIZE_PIPELINE.run(self, ctx, &mut img, &po, Some(imgdata))?;

        let out_data = save_image(ctx, &mut img, &po)?;

        let result = get_image_size(&img);

        Ok(ProcessingResult {
            out_data,
            origin_width,
            origin_height,
            result_width: result.width,
            result_height: result.height,
        })
    }

    /// Checks the image dimensions and the number of frames against the
    /// security options. Returns the width and the height.
    pub(crate) fn check_image_size(
        &self,
        img: &Image,
        imgtype: Type,
        po: &ProcessingOptions<'_>,
    ) -> Result<(i64, i64)> {
        let ImageSize {
            width,
            height,
            frames,
        } = get_image_size(img);

        // We don't check vector image dimensions as we can render it in any
        // size.
        if !imgtype.is_vector() {
            self.security_checker
                .check_dimensions(po, width, height, frames, img.bands())?;
        }

        Ok((width, height))
    }

    fn should_skip_standard_processing(&self, in_format: Type, po: &ProcessingOptions<'_>) -> bool {
        let out_format = po.format();
        let skip_processing = po.should_skip_format_processing(in_format);

        if in_format == Type::Svg {
            return match out_format {
                Type::Svg => true,
                Type::Unknown => !self.config.always_rasterize_svg || skip_processing,
                _ => false,
            };
        }

        skip_processing && (in_format == out_format || out_format == Type::Unknown)
    }

    /// Returns the original image data. SVG images are sanitized if configured
    /// to do so.
    fn skip_standard_processing(
        &self,
        img: &Image,
        imgdata: &ImageData,
        po: &ProcessingOptions<'_>,
    ) -> Result<ProcessingResult> {
        // Even if we skip standard processing, we still need to check image
        // dimensions to not send an image bomb to the client.
        let (width, height) = self.check_image_size(img, imgdata.format(), po)?;

        Ok(ProcessingResult {
            out_data: self.svg.process(po, imgdata)?,
            origin_width: width,
            origin_height: height,
            result_width: width,
            result_height: height,
        })
    }

    /// Determines the output format based on the processing options and image
    /// properties, and stores it in the options.
    fn determine_output_format(
        &self,
        img: &Image,
        imgdata: &ImageData,
        po: &ProcessingOptions<'_>,
        animated: bool,
    ) -> Result<Type> {
        let expect_transparency = !po.should_flatten()
            && (img.has_alpha() || po.padding_enabled() || po.extend_enabled());

        let mut format = po.format();

        if format == Type::Svg {
            // At this point we can't allow the requested format to be SVG as we
            // can't save SVGs.
            return Err(new_save_format_error(format));
        }

        if format == Type::Unknown {
            format = if po.prefer_jxl() && !animated {
                Type::Jxl
            } else if po.prefer_avif() && !animated {
                Type::Avif
            } else if po.prefer_webp() {
                Type::Webp
            } else if self.config.preferred_formats.contains(&imgdata.format()) {
                imgdata.format()
            } else {
                self.find_preferred_format(animated, expect_transparency)
            };
        } else if po.enforce_jxl() && !animated {
            format = Type::Jxl;
        } else if po.enforce_avif() && !animated {
            format = Type::Avif;
        } else if po.enforce_webp() {
            format = Type::Webp;
        }

        po.set_format(format);

        if !vips::supports_save(format) {
            return Err(new_save_format_error(format));
        }

        Ok(format)
    }

    fn find_preferred_format(&self, animated: bool, expect_transparency: bool) -> Type {
        let formats = &self.config.preferred_formats;

        formats
            .iter()
            .copied()
            .find(|format| {
                (!animated || format.supports_animation_save())
                    && (!expect_transparency || format.supports_alpha())
            })
            .unwrap_or(formats[0])
    }

    fn transform_animated(
        &self,
        ctx: &server::Context,
        img: &mut Image,
        po: &ProcessingOptions<'_>,
    ) -> Result<()> {
        if po.trim_enabled() {
            tracing::warn!("Trim is not supported for animated images");
            po.disable_trim();
        }

        let frames_count = img.pages_loaded();

        // The frames lose the delays and the loop count, so we'll need to set
        // them back later. 0 means infinite looping.
        let mut delay = img.get_int_slice_default(c"delay", Vec::new())?;
        let loop_count = img.get_int_default(c"loop", 0)?;

        // It's more efficient to apply the watermark to all frames at once
        // after they are processed.
        let watermark_opacity = po.watermark_opacity();
        if watermark_opacity > 0.0 {
            po.delete_watermark_opacity();
        }

        let result = self.transform_frames(ctx, img, po, frames_count);

        // Also after an error: the caller owns the options.
        if watermark_opacity > 0.0 {
            po.set_watermark_opacity(watermark_opacity);
        }

        let frame_height = result?;

        if watermark_opacity > 0.0 && self.watermark_provider.is_some() {
            // Set by the pipeline.
            let dpr_scale = img
                .get_double_default(c"imgproxy-dpr-scale", 1.0)
                .unwrap_or(1.0);

            self.apply_watermark(ctx, img, po, dpr_scale, frames_count)?;
        }

        if delay.is_empty() {
            // 25 FPS.
            delay = vec![40; frames_count as usize];
        } else {
            delay.truncate(frames_count as usize);
        }

        // Mark the image as animated so that `strip` doesn't remove the
        // animation data.
        img.set_int(c"imgproxy-is-animated", 1);
        img.set_int(c"page-height", frame_height);
        img.set_int_slice(c"delay", &delay);
        img.set_int(c"loop", loop_count);
        img.set_int(c"n-pages", img.height() / frame_height);

        Ok(())
    }

    /// Runs the main pipeline on every frame and replaces the image with the
    /// joined results. Returns the height of the first processed frame.
    fn transform_frames(
        &self,
        ctx: &server::Context,
        img: &mut Image,
        po: &ProcessingOptions<'_>,
        frames_count: i64,
    ) -> Result<i64> {
        let width = img.width();
        let frame_height = img.page_height();

        let mut frames = Vec::with_capacity(frames_count as usize);

        for i in 0..frames_count {
            // Libvips loads animated images as a single image with frames
            // stacked vertically.
            let mut frame = img.extract(0, i * frame_height, width, frame_height)?;

            // Without the image data there is no scale-on-load.
            MAIN_PIPELINE.run(self, ctx, &mut frame, po, None)?;

            // If the frame was scaled down, it's better to copy it to RAM to
            // speed up further processing.
            if matches!(frame.get_int_default(c"imgproxy-scaled-down", 0), Ok(1)) {
                frame.copy_memory()?;
                check_timeout(ctx)?;
            }

            frames.push(frame);
        }

        img.arrayjoin(&frames)?;

        Ok(frames[0].height())
    }
}

/// Loads a single page/frame of the image. Returns true if it is the embedded
/// thumbnail.
fn initial_load_image(
    img: &mut Image,
    imgdata: &ImageData,
    enforce_thumbnail: bool,
) -> Result<bool> {
    if enforce_thumbnail && imgdata.format().supports_thumbnail() {
        match load_thumbnail(img, imgdata) {
            Ok(()) => return Ok(true),
            Err(err) => tracing::debug!("Can't load thumbnail: {err}"),
        }
    }

    load(img, imgdata, 1.0, 0, 1)?;
    Ok(false)
}

/// Loads all the frames of an animated image up to the limit; for others, only
/// removes the animation-related data.
fn reload_image_for_processing(
    img: &mut Image,
    imgdata: &ImageData,
    po: &ProcessingOptions<'_>,
    as_animated: bool,
) -> Result<()> {
    if as_animated {
        let frames = img.pages().min(po.max_animation_frames());
        return load(img, imgdata, 1.0, 0, frames);
    }

    img.remove_animation()
}

/// The size of a single frame with the orientation applied, and the number of
/// frames.
fn get_image_size(img: &Image) -> ImageSize {
    let (mut width, mut height) = (img.width(), img.height());
    let mut frames = 1;

    if img.is_animated() {
        height = img.page_height();
        frames = img.pages_loaded();
    }

    // The image is rotated by 90 or 270 degrees.
    if (5..=8).contains(&img.orientation()) {
        (width, height) = (height, width);
    }

    ImageSize {
        width,
        height,
        frames,
    }
}

fn save_image(
    ctx: &server::Context,
    img: &mut Image,
    po: &ProcessingOptions<'_>,
) -> Result<ImageData> {
    let mut out_format = po.format();

    // AVIF has a minimal dimension of 16 pixels. If one of the dimensions is
    // less, we need to switch to another format.
    if out_format == Type::Avif && (img.width() < 16 || img.height() < 16) {
        out_format = if img.has_alpha() {
            Type::Png
        } else {
            Type::Jpeg
        };

        po.set_format(out_format);

        tracing::warn!(
            "Minimal dimension of AVIF is 16, current image size is {}x{}. Image will be saved as {}",
            img.width(),
            img.height(),
            out_format,
        );
    }

    let quality = po.quality(out_format);
    let max_bytes = po.max_bytes();

    if max_bytes > 0 && out_format.supports_quality() {
        return save_to_fit_bytes(ctx, img, out_format, quality, max_bytes, po);
    }

    save(img, out_format, quality)
}
