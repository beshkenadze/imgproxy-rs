use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_options::{Options, keys};

use crate::Config;
use crate::errors::new_image_resolution_error;

/// The maximum allowed number of source image bands (CMYK + alpha).
pub const MAX_SRC_BANDS: i64 = 5;

#[derive(Debug)]
pub struct Checker {
    pub(crate) config: Config,
}

impl Checker {
    /// Validates `config`; see [`Config::validate`] for `env`.
    pub fn new(config: Config, env: &Env) -> Result<Self> {
        config.validate(env)?;
        Ok(Self { config })
    }

    pub fn max_src_resolution(&self, o: &Options) -> i64 {
        o.get_int(keys::MAX_SRC_RESOLUTION, self.config.max_src_resolution)
    }

    pub fn max_src_file_size(&self, o: &Options) -> i64 {
        o.get_int(keys::MAX_SRC_FILE_SIZE, self.config.max_src_file_size)
    }

    pub fn max_animation_frames(&self, o: &Options) -> i64 {
        o.get_int(keys::MAX_ANIMATION_FRAMES, self.config.max_animation_frames)
    }

    pub fn max_animation_frame_resolution(&self, o: &Options) -> i64 {
        o.get_int(
            keys::MAX_ANIMATION_FRAME_RESOLUTION,
            self.config.max_animation_frame_resolution,
        )
    }

    pub fn max_result_dimension(&self, o: &Options) -> i64 {
        o.get_int(keys::MAX_RESULT_DIMENSION, self.config.max_result_dimension)
    }

    /// Checks that the dimensions are within the allowed limits.
    pub fn check_dimensions(
        &self,
        o: &Options,
        width: i64,
        height: i64,
        frames: i64,
        bands: i64,
    ) -> Result<()> {
        if bands > MAX_SRC_BANDS {
            return Err(new_image_resolution_error(
                "Source image has too many bands",
            ));
        }

        let frames = frames.max(1);
        // Go integers wrap on overflow.
        let frame_res = width.wrapping_mul(height);
        let max_frame_res = self.max_animation_frame_resolution(o);

        if frames > 1 && max_frame_res > 0 {
            if frame_res > max_frame_res {
                return Err(new_image_resolution_error(
                    "Source image frame resolution is too big",
                ));
            }
            return Ok(());
        }

        if frame_res.wrapping_mul(frames) > self.max_src_resolution(o) {
            return Err(new_image_resolution_error(
                "Source image resolution is too big",
            ));
        }

        Ok(())
    }
}

// The Go package has no tests for this file.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ImageResolutionError;

    fn check(max_frame_res: i64, dims: (i64, i64, i64, i64), o: &Options) -> Option<String> {
        let config = Config {
            max_src_resolution: 100,
            max_animation_frame_resolution: max_frame_res,
            ..Config::default()
        };
        let checker = Checker::new(config, &Env::default()).unwrap();
        let (width, height, frames, bands) = dims;

        checker
            .check_dimensions(o, width, height, frames, bands)
            .err()
            .map(|err| {
                assert!(err.is::<ImageResolutionError>());
                assert_eq!(err.status_code(), 422);
                assert_eq!(err.public_message(), "Invalid source image");
                assert!(!err.should_report());
                err.to_string()
            })
    }

    #[test]
    fn check_dimensions() {
        const TOO_BIG: Option<&str> = Some("Source image resolution is too big");
        const FRAME_TOO_BIG: Option<&str> = Some("Source image frame resolution is too big");
        const BANDS: Option<&str> = Some("Source image has too many bands");

        for (max_frame_res, dims, expected) in [
            (0, (10, 10, 1, 5), None),
            (0, (10, 10, 0, 3), None),
            (0, (10, 10, 1, 6), BANDS),
            (0, (10, 11, 1, 3), TOO_BIG),
            (0, (10, 10, 2, 3), TOO_BIG),
            (50, (5, 10, 1000, 3), None),
            (50, (10, 10, 2, 3), FRAME_TOO_BIG),
            (50, (10, 10, 1, 3), None),
        ] {
            assert_eq!(
                check(max_frame_res, dims, &Options::new()).as_deref(),
                expected,
                "{max_frame_res} {dims:?}"
            );
        }
    }

    #[test]
    fn options_override_config() {
        let o = Options::new();
        o.set(keys::MAX_SRC_RESOLUTION, 200_i64);
        assert_eq!(check(0, (10, 20, 1, 3), &o), None);

        let checker = Checker::new(Config::default(), &Env::default()).unwrap();
        assert_eq!(checker.max_src_resolution(&o), 200);
        assert_eq!(checker.max_animation_frames(&o), 1);
        assert_eq!(checker.max_src_file_size(&o), 0);
        assert_eq!(checker.max_result_dimension(&o), 0);
    }
}
