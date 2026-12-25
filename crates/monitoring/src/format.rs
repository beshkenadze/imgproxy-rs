//! Port of the Go `monitoring/format` package.

use imgproxy_base::errctx::Error;

pub fn format_segment_name(name: &str) -> String {
    name.to_lowercase().replace(' ', "_")
}

/// Formats an error category with the concrete type of the error.
pub fn format_err_type(err_type: &str, err: &Error) -> String {
    format!("{err_type}_error ({})", err.error_type())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_names() {
        assert_eq!(format_segment_name("Processing image"), "processing_image");

        let formatted = format_err_type("timeout", &Error::text("boom"));
        assert!(formatted.starts_with("timeout_error ("), "{formatted}");
        assert!(formatted.ends_with("TextError)"), "{formatted}");
    }
}
