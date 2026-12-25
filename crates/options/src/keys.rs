//! Port of the Go `options/keys` package: the names of the known options.

use std::fmt::Display;

pub const WIDTH: &str = "width";
pub const HEIGHT: &str = "height";

pub const MIN_WIDTH: &str = "min-width";
pub const MIN_HEIGHT: &str = "min-height";

pub const ENLARGE: &str = "enlarge";

pub const EXTEND_ENABLED: &str = "extend.enabled";
pub const EXTEND_GRAVITY: &str = "extend.gravity";
pub const EXTEND_GRAVITY_TYPE: &str = "extend.gravity.type";
pub const EXTEND_GRAVITY_X_OFFSET: &str = "extend.gravity.x_offset";
pub const EXTEND_GRAVITY_Y_OFFSET: &str = "extend.gravity.y_offset";

pub const EXTEND_ASPECT_RATIO_ENABLED: &str = "extend_aspect_ratio.enabled";
pub const EXTEND_ASPECT_RATIO_GRAVITY: &str = "extend_aspect_ratio.gravity";
pub const EXTEND_ASPECT_RATIO_GRAVITY_TYPE: &str = "extend_aspect_ratio.gravity.type";
pub const EXTEND_ASPECT_RATIO_GRAVITY_X_OFFSET: &str = "extend_aspect_ratio.gravity.x_offset";
pub const EXTEND_ASPECT_RATIO_GRAVITY_Y_OFFSET: &str = "extend_aspect_ratio.gravity.y_offset";

pub const RESIZING_TYPE: &str = "resizing_type";

pub const ZOOM_WIDTH: &str = "zoom_width";
pub const ZOOM_HEIGHT: &str = "zoom_height";

pub const DPR: &str = "dpr";

pub const GRAVITY: &str = "gravity";
pub const GRAVITY_TYPE: &str = "gravity.type";
pub const GRAVITY_X_OFFSET: &str = "gravity.x_offset";
pub const GRAVITY_Y_OFFSET: &str = "gravity.y_offset";

pub const CROP_WIDTH: &str = "crop.width";
pub const CROP_HEIGHT: &str = "crop.height";
pub const CROP_GRAVITY: &str = "crop.gravity";
pub const CROP_GRAVITY_TYPE: &str = "crop.gravity.type";
pub const CROP_GRAVITY_X_OFFSET: &str = "crop.gravity.x_offset";
pub const CROP_GRAVITY_Y_OFFSET: &str = "crop.gravity.y_offset";

pub const PADDING_TOP: &str = "padding.top";
pub const PADDING_RIGHT: &str = "padding.right";
pub const PADDING_BOTTOM: &str = "padding.bottom";
pub const PADDING_LEFT: &str = "padding.left";

pub const TRIM_THRESHOLD: &str = "trim.threshold";
pub const TRIM_COLOR: &str = "trim.color";
pub const TRIM_EQUAL_HOR: &str = "trim.equal_horizontal";
pub const TRIM_EQUAL_VER: &str = "trim.equal_vertical";

pub const ROTATE: &str = "rotate";

pub const FLIP_HORIZONTAL: &str = "flip.horizontal";
pub const FLIP_VERTICAL: &str = "flip.vertical";

pub const QUALITY: &str = "quality";

pub const MAX_BYTES: &str = "max_bytes";

pub const BACKGROUND: &str = "background";

pub const BLUR: &str = "blur";
pub const SHARPEN: &str = "sharpen";
pub const PIXELATE: &str = "pixelate";

pub const WATERMARK_OPACITY: &str = "watermark.opacity";
pub const WATERMARK_POSITION: &str = "watermark.position";
pub const WATERMARK_X_OFFSET: &str = "watermark.x_offset";
pub const WATERMARK_Y_OFFSET: &str = "watermark.y_offset";
pub const WATERMARK_SCALE: &str = "watermark.scale";

pub const FORMAT: &str = "format";

pub const CACHE_BUSTER: &str = "cachebuster";

pub const SKIP_PROCESSING: &str = "skip_processing";

pub const RAW: &str = "raw";

pub const FILENAME: &str = "filename";

pub const EXPIRES: &str = "expires";

pub const STRIP_METADATA: &str = "strip_metadata";
pub const KEEP_COPYRIGHT: &str = "keep_copyright";
pub const STRIP_COLOR_PROFILE: &str = "strip_color_profile";

pub const PRESERVE_HDR: &str = "preserve_hdr";

pub const AUTO_ROTATE: &str = "auto_rotate";

pub const ENFORCE_THUMBNAIL: &str = "enforce_thumbnail";

pub const RETURN_ATTACHMENT: &str = "return_attachment";

pub const MAX_SRC_RESOLUTION: &str = "max_src_resolution";
pub const MAX_SRC_FILE_SIZE: &str = "max_src_file_size";
pub const MAX_ANIMATION_FRAMES: &str = "max_animation_frames";
pub const MAX_ANIMATION_FRAME_RESOLUTION: &str = "max_animation_frame_resolution";
pub const MAX_RESULT_DIMENSION: &str = "max_result_dimension";

pub const PREFER_WEBP: &str = "prefer_webp";
pub const ENFORCE_WEBP: &str = "enforce_webp";
pub const PREFER_AVIF: &str = "prefer_avif";
pub const ENFORCE_AVIF: &str = "enforce_avif";
pub const PREFER_JXL: &str = "prefer_jxl";
pub const ENFORCE_JXL: &str = "enforce_jxl";

pub const USED_PRESETS: &str = "used_presets";

pub const PREFIX_EXTEND: &str = "extend";
pub const PREFIX_EXTEND_ASPECT_RATIO: &str = "extend_aspect_ratio";

pub const PREFIX_FORMAT_QUALITY: &str = "format_quality";

pub const SUFFIX_ENABLED: &str = ".enabled";
pub const SUFFIX_GRAVITY: &str = ".gravity";
pub const SUFFIX_TYPE: &str = ".type";
pub const SUFFIX_X_OFFSET: &str = ".x_offset";
pub const SUFFIX_Y_OFFSET: &str = ".y_offset";

pub fn format_quality(format: impl Display) -> String {
    format!("{PREFIX_FORMAT_QUALITY}.{format}")
}
