use imgproxy_base::imath;
use imgproxy_vips::Image;

use crate::ResizeType;
use crate::pipeline::Context;

/// The size of an image after its rotation, and the rotation that its metadata
/// asks for.
pub(crate) struct Geometry {
    pub(crate) width: i64,
    pub(crate) height: i64,
    pub(crate) angle: i64,
    pub(crate) flip: bool,
}

pub(crate) fn extract_geometry(img: &Image, base_angle: i64, auto_rotate: bool) -> Geometry {
    let (mut width, mut height) = (img.width(), img.height());
    let (angle, flip) = angle_flip(img, auto_rotate);

    if (angle + base_angle) % 180 != 0 {
        (width, height) = (height, width);
    }

    Geometry {
        width,
        height,
        angle,
        flip,
    }
}

fn angle_flip(img: &Image, auto_rotate: bool) -> (i64, bool) {
    if !auto_rotate {
        return (0, false);
    }

    match img.orientation() {
        2 => (0, true),
        3 => (180, false),
        4 => (180, true),
        5 => (90, true),
        6 => (90, false),
        7 => (270, true),
        8 => (270, false),
        _ => (0, false),
    }
}

/// Calculates the crop size based on the original size and the crop scale.
fn calc_crop_size(orig: i64, crop: f64) -> i64 {
    if crop == 0.0 {
        0
    } else if crop >= 1.0 {
        crop as i64
    } else {
        imath::scale(orig, crop).max(1)
    }
}

impl Context<'_> {
    fn calc_scale(&mut self, width: i64, height: i64) {
        let po = &self.po;

        let (mut wshrink, mut hshrink) = (1.0_f64, 1.0_f64);
        let (src_w, src_h) = (width as f64, height as f64);

        let po_width = po.width();
        let po_height = po.height();

        let dst_w = imath::non_zero(po_width as f64, src_w);
        let dst_h = imath::non_zero(po_height as f64, src_h);

        if dst_w != src_w {
            wshrink = src_w / dst_w;
        }

        if dst_h != src_h {
            hshrink = src_h / dst_h;
        }

        if wshrink != 1.0 || hshrink != 1.0 {
            let mut rt = po.resizing_type();

            if rt == ResizeType::Auto {
                let src_d = src_w - src_h;
                let dst_d = dst_w - dst_h;

                rt = if (src_d >= 0.0 && dst_d >= 0.0) || (src_d < 0.0 && dst_d < 0.0) {
                    ResizeType::Fill
                } else {
                    ResizeType::Fit
                };
            }

            if po_width == 0 && rt != ResizeType::Force {
                wshrink = hshrink;
            } else if po_height == 0 && rt != ResizeType::Force {
                hshrink = wshrink;
            } else if rt == ResizeType::Fit {
                wshrink = imath::max_f64(wshrink, hshrink);
                hshrink = wshrink;
            } else if rt == ResizeType::Fill || rt == ResizeType::FillDown {
                wshrink = imath::min_f64(wshrink, hshrink);
                hshrink = wshrink;
            }
        }

        wshrink /= po.zoom_width();
        hshrink /= po.zoom_height();

        self.dpr_scale = po.dpr();

        let is_vector = self.img_data.is_some_and(|d| d.format().is_vector());

        if !po.enlarge() && !is_vector {
            let min_shrink = imath::min_f64(wshrink, hshrink);
            if min_shrink < 1.0 {
                wshrink /= min_shrink;
                hshrink /= min_shrink;

                // We can't reach the target size, because the image is smaller
                // than it and the enlargement is disabled. If the DPR scale is
                // less than 1, the image will be downscaled, moving even
                // further from the target size, so we need to compensate it.
                // The compensation may increase the DPR scale too much, but
                // this is handled below.
                //
                // If extend is enabled, we want to keep the composition of the
                // resulting image the same regardless of the DPR, so we don't
                // apply this compensation.
                if !po.extend_enabled() {
                    self.dpr_scale /= min_shrink;
                }
            }

            // The minimum of wshrink and hshrink is the maximum DPR scale that
            // can be used without enlarging the image.
            self.dpr_scale = imath::min_f64(self.dpr_scale, imath::min_f64(wshrink, hshrink));
        }

        let min_width = po.min_width();
        if min_width > 0 {
            let min_shrink = src_w / min_width as f64;
            if min_shrink < wshrink {
                hshrink /= wshrink / min_shrink;
                wshrink = min_shrink;
            }
        }

        let min_height = po.min_height();
        if min_height > 0 {
            let min_shrink = src_h / min_height as f64;
            if min_shrink < hshrink {
                wshrink /= hshrink / min_shrink;
                hshrink = min_shrink;
            }
        }

        wshrink /= self.dpr_scale;
        hshrink /= self.dpr_scale;

        if wshrink > src_w {
            wshrink = src_w;
        }

        if hshrink > src_h {
            hshrink = src_h;
        }

        self.wscale = 1.0 / wshrink;
        self.hscale = 1.0 / hshrink;
    }

    fn calc_sizes(&mut self, width_to_scale: i64, height_to_scale: i64) {
        let po = &self.po;

        self.target_width = imath::scale(po.width(), self.dpr_scale * po.zoom_width());
        self.target_height = imath::scale(po.height(), self.dpr_scale * po.zoom_height());

        self.scaled_width = imath::scale(width_to_scale, self.wscale);
        self.scaled_height = imath::scale(height_to_scale, self.hscale);

        let target_w = self.target_width as f64;
        let target_h = self.target_height as f64;

        self.result_crop_width = self.target_width;
        self.result_crop_height = self.target_height;

        if po.resizing_type() == ResizeType::FillDown && !po.enlarge() {
            let diff_w = target_w / self.scaled_width as f64;
            let diff_h = target_h / self.scaled_height as f64;

            if diff_w > diff_h && diff_w > 1.0 {
                self.result_crop_height = imath::scale(self.scaled_width, target_h / target_w);
                self.result_crop_width = self.scaled_width;
            } else if diff_h > diff_w && diff_h > 1.0 {
                self.result_crop_width = imath::scale(self.scaled_height, target_w / target_h);
                self.result_crop_height = self.scaled_height;
            }
        }

        if po.extend_aspect_ratio_enabled() && self.target_width > 0 && self.target_height > 0 {
            let out_width = imath::min_non_zero(self.scaled_width, self.result_crop_width);
            let out_height = imath::min_non_zero(self.scaled_height, self.result_crop_height);

            let diff_w = target_w / out_width as f64;
            let diff_h = target_h / out_height as f64;

            if diff_h > diff_w {
                self.extend_aspect_ratio_height = imath::scale(out_width, target_h / target_w);
                self.extend_aspect_ratio_width = out_width;
            } else if diff_w > diff_h {
                self.extend_aspect_ratio_width = imath::scale(out_height, target_w / target_h);
                self.extend_aspect_ratio_height = out_height;
            }
        }
    }

    fn limit_scale(&mut self, width_to_scale: i64, height_to_scale: i64) {
        let po = &self.po;
        let max_result_dim = po.max_result_dimension();

        if max_result_dim <= 0 {
            return;
        }

        let mut out_width = imath::min_non_zero(self.scaled_width, self.result_crop_width);
        let mut out_height = imath::min_non_zero(self.scaled_height, self.result_crop_height);

        if po.extend_enabled() {
            out_width = out_width.max(self.target_width);
            out_height = out_height.max(self.target_height);
        } else if po.extend_aspect_ratio_enabled() {
            out_width = out_width.max(self.extend_aspect_ratio_width);
            out_height = out_height.max(self.extend_aspect_ratio_height);
        }

        out_width += imath::scale_to_even(po.padding_left(), self.dpr_scale);
        out_width += imath::scale_to_even(po.padding_right(), self.dpr_scale);
        out_height += imath::scale_to_even(po.padding_top(), self.dpr_scale);
        out_height += imath::scale_to_even(po.padding_bottom(), self.dpr_scale);

        if out_width > max_result_dim || out_height > max_result_dim {
            let down_scale = max_result_dim as f64 / out_width.max(out_height) as f64;

            // Prevent scaling below 1px.
            // Comparisons, as in Go: a NaN scale stays NaN.
            self.wscale *= down_scale;
            self.hscale *= down_scale;

            let min_wscale = 1.0 / width_to_scale as f64;
            if self.wscale < min_wscale {
                self.wscale = min_wscale;
            }
            let min_hscale = 1.0 / height_to_scale as f64;
            if self.hscale < min_hscale {
                self.hscale = min_hscale;
            }

            self.dpr_scale *= down_scale;

            self.calc_sizes(width_to_scale, height_to_scale);
        }
    }

    /// Calculates the parameters from the current image size. A step that
    /// changes the size of the source image (like trim) must call this when it
    /// is done.
    pub(crate) fn calc_params(&mut self) {
        let Geometry {
            width,
            height,
            angle,
            flip,
        } = extract_geometry(self.img, self.po.rotate(), self.po.auto_rotate());

        self.src_width = width;
        self.src_height = height;
        self.angle = angle;
        self.flip = flip;

        self.crop_width = calc_crop_size(width, self.po.crop_width());
        self.crop_height = calc_crop_size(height, self.po.crop_height());

        let width_to_scale = imath::min_non_zero(self.crop_width, width);
        let height_to_scale = imath::min_non_zero(self.crop_height, height);

        self.calc_scale(width_to_scale, height_to_scale);
        self.calc_sizes(width_to_scale, height_to_scale);
        self.limit_scale(width_to_scale, height_to_scale);
    }
}
