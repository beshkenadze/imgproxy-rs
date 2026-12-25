use std::ffi::{CStr, CString};
use std::fmt;

use imgproxy_base::errctx::Error;

use crate::ffi;

#[derive(Debug)]
pub struct VipsError(String);

impl fmt::Display for VipsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VipsError {}

/// Go `badImageErrRe`: `^(\S+)load_source: `, `^(\S+)2vips: `, `^VipsJpeg: `
/// and `XML parse error: ` anywhere. Only the first line of a multi-line
/// message can match the anchored ones.
fn is_bad_image_error(msg: &str) -> bool {
    let is_loader = |domain: &str| {
        ["load_source", "2vips"]
            .iter()
            .any(|suffix| domain.strip_suffix(suffix).is_some_and(|s| !s.is_empty()))
            || domain == "VipsJpeg"
    };

    msg.split_once(|c: char| c.is_ascii_whitespace())
        .filter(|(token, _)| msg[token.len()..].starts_with(' '))
        .and_then(|(token, _)| token.strip_suffix(':'))
        .is_some_and(is_loader)
        || msg.contains("XML parse error: ")
}

pub(crate) fn new_vips_error(msg: impl Into<String>) -> Error {
    let msg = msg.into();
    let bad_image = is_bad_image_error(&msg);
    let err = Error::new(VipsError(msg));

    if bad_image {
        err.with_status_code(422)
            .with_public_message("Broken or unsupported image")
    } else {
        err
    }
}

/// Go `Error()`: takes the content of the process-wide libvips error buffer.
///
/// Go reads the buffer and then clears it in two steps, which is a data race;
/// `vips_error_buffer_copy` does both under the libvips lock.
pub(crate) fn last_error() -> Error {
    // SAFETY: the function returns a NUL-terminated string that we own.
    let msg = unsafe {
        let buf = ffi::vips_error_buffer_copy();
        let msg = CStr::from_ptr(buf).to_string_lossy().into_owned();
        ffi::g_free(buf.cast());
        msg
    };

    new_vips_error(msg.trim())
}

/// Appends a message to the libvips error buffer.
pub(crate) fn vips_error(function: &CStr, msg: &str) {
    let msg = CString::new(msg.replace('\0', "")).expect("NUL bytes are removed");

    // SAFETY: both strings are NUL-terminated and libvips copies them.
    unsafe { ffi::vips_error_go(function.as_ptr(), msg.as_ptr()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_image_errors_are_unprocessable() {
        for msg in [
            "pngload_source: libspng read error",
            "jpeg2vips: out of order read",
            "VipsJpeg: Premature end of JPEG file",
            "svgload_source: \nmore",
            "anything: XML parse error: line 1",
        ] {
            let err = new_vips_error(msg);
            assert_eq!(err.status_code(), 422, "{msg}");
            assert_eq!(err.public_message(), "Broken or unsupported image");
            assert_eq!(err.to_string(), msg);
            assert!(err.is::<VipsError>());
        }
    }

    #[test]
    fn other_errors_are_internal() {
        for msg in [
            "",
            "load_source: x",
            "2vips: x",
            "pngload_source:",
            "pngload_source:\tx",
            "pngload_source x",
            "xVipsJpeg: x",
            "first: x\npngload_source: y",
            "a pngload_source: y",
            "vips_foreign_load_bmp_header: x",
        ] {
            let err = new_vips_error(msg);
            assert_eq!(err.status_code(), 500, "{msg}");
            assert_eq!(err.public_message(), "Internal error");
        }
    }
}
