//! Port of the Go `processing` package: the image pipeline.
//!
//! Everything here is synchronous: run [`Processor::process_image`] inside one
//! `tokio::task::spawn_blocking` closure.

mod apply_filters;
mod calc_position;
mod colorspace_to_processing;
mod colorspace_to_result;
mod config;
mod crop;
mod errors;
mod extend;
mod fix_size;
mod flatten;
mod gravity;
mod gravity_type;
mod load;
mod options;
mod padding;
mod pipeline;
mod prepare;
mod processing;
mod processor;
mod resize_type;
mod rotate_and_flip;
mod save_fit_bytes;
mod scale;
mod scale_on_load;
mod strip_metadata;
mod strip_xmp;
mod trim;
mod vector_guard_scale;
mod watermark;

pub use config::Config;
pub use errors::SaveFormatError;
pub use gravity_type::{
    CROP_GRAVITY_TYPES, EXTEND_GRAVITY_TYPES, GRAVITY_TYPES, GravityType, WATERMARK_GRAVITY_TYPES,
};
pub use processing::ProcessingResult;
pub use processor::Processor;
pub use resize_type::{RESIZE_TYPES, ResizeType};

/// For `tests/strip_metadata.rs` only (Go `export_test.go`).
#[doc(hidden)]
pub use strip_metadata::strip_ps3;

#[cfg(test)]
mod tests {
    use super::*;
    use imgproxy_options::{OptionValue, Options};

    #[test]
    fn names() {
        assert_eq!(GravityType::Unknown.as_str(), "");
        assert_eq!(GravityType::NorthWest.to_string(), "nowe");
        assert_eq!(GravityType::Replicate.as_str(), "re");
        assert_eq!(ResizeType::default().as_str(), "fit");
        assert_eq!(ResizeType::FillDown.to_string(), "fill-down");
    }

    #[test]
    fn json_form() {
        assert_eq!(GravityType::Smart.to_json(), serde_json::json!("sm"));
        assert_eq!(GravityType::Unknown.to_json(), serde_json::Value::Null);
        assert_eq!(ResizeType::Auto.to_json(), serde_json::json!("auto"));
    }

    #[test]
    fn stored_in_options() {
        let o = Options::new();
        o.set("gravity.type", GravityType::FocusPoint);
        assert_eq!(
            o.get("gravity.type", GravityType::Unknown),
            GravityType::FocusPoint
        );
        assert_eq!(o.get("resizing_type", ResizeType::Fit), ResizeType::Fit);
    }
}
