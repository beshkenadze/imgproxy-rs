use imgproxy_base::errctx::Result;
use imgproxy_imagedata::ImageData;
use imgproxy_server as server;
use imgproxy_vips::Image;

use crate::gravity::GravityOptions;
use crate::options::ProcessingOptions;
use crate::{GravityType, Processor};

/// The state that the steps of a pipeline share.
pub(crate) struct Context<'a> {
    /// The context to check for timeouts and cancellations.
    pub(crate) ctx: &'a server::Context,

    /// The image being processed.
    pub(crate) img: &'a mut Image,

    /// The processing options this pipeline runs with.
    pub(crate) po: ProcessingOptions<'a>,

    /// The original image data; `None` for a frame of an animated image.
    pub(crate) img_data: Option<&'a ImageData>,

    pub(crate) src_width: i64,
    pub(crate) src_height: i64,
    pub(crate) angle: i64,
    pub(crate) flip: bool,

    pub(crate) crop_width: i64,
    pub(crate) crop_height: i64,
    pub(crate) crop_gravity: GravityOptions,

    pub(crate) wscale: f64,
    pub(crate) hscale: f64,

    pub(crate) dpr_scale: f64,

    /// The base shrink factor for vector images. It is used to downscale the
    /// input vector image to the maximum allowed resolution.
    pub(crate) vector_base_shrink: f64,

    /// The width we aim to get: the requested width scaled according to the
    /// processing options. 0 if the options have no width.
    pub(crate) target_width: i64,
    /// The height we aim to get: the requested height scaled according to the
    /// processing options. 0 if the options have no height.
    pub(crate) target_height: i64,

    /// The width of the image after cropping, scaling and rotating.
    pub(crate) scaled_width: i64,
    /// The height of the image after cropping, scaling and rotating.
    pub(crate) scaled_height: i64,

    /// The width of the result crop according to the resizing type.
    pub(crate) result_crop_width: i64,
    /// The height of the result crop according to the resizing type.
    pub(crate) result_crop_height: i64,

    /// The width of the image extended to the requested aspect ratio. 0 if the
    /// options lack a dimension or the image already has that aspect ratio.
    pub(crate) extend_aspect_ratio_width: i64,
    /// The height of the image extended to the requested aspect ratio. 0 if
    /// the options lack a dimension or the image already has that aspect ratio.
    pub(crate) extend_aspect_ratio_height: i64,
}

impl<'a> Context<'a> {
    fn new(
        ctx: &'a server::Context,
        img: &'a mut Image,
        po: ProcessingOptions<'a>,
        img_data: Option<&'a ImageData>,
    ) -> Self {
        let mut crop_gravity = po.crop_gravity();

        // If crop gravity is not set, use the general gravity option.
        if crop_gravity.gravity_type == GravityType::Unknown {
            crop_gravity = po.gravity();
        }

        Self {
            ctx,
            img,
            po,
            img_data,
            src_width: 0,
            src_height: 0,
            angle: 0,
            flip: false,
            crop_width: 0,
            crop_height: 0,
            crop_gravity,
            wscale: 1.0,
            hscale: 1.0,
            dpr_scale: 1.0,
            vector_base_shrink: 1.0,
            target_width: 0,
            target_height: 0,
            scaled_width: 0,
            scaled_height: 0,
            result_crop_width: 0,
            result_crop_height: 0,
            extend_aspect_ratio_width: 0,
            extend_aspect_ratio_height: 0,
        }
    }
}

pub(crate) type Step = fn(&Processor, &mut Context<'_>) -> Result<()>;

/// The steps, written as `Pipeline(&[Processor::trim, ...])`.
pub(crate) struct Pipeline(pub(crate) &'static [Step]);

impl Pipeline {
    pub(crate) fn run(
        &self,
        p: &Processor,
        ctx: &server::Context,
        img: &mut Image,
        po: &ProcessingOptions<'_>,
        img_data: Option<&ImageData>,
    ) -> Result<()> {
        let mut c = Context::new(ctx, img, po.clone(), img_data);
        c.calc_params();

        for step in self.0 {
            step(p, &mut c)?;
            check_timeout(ctx)?;
        }

        c.img.set_double(c"imgproxy-dpr-scale", c.dpr_scale);

        Ok(())
    }
}

/// Go `server.CheckTimeout`.
pub(crate) fn check_timeout(ctx: &server::Context) -> Result<()> {
    ctx.check_timeout().map_or(Ok(()), Err)
}
