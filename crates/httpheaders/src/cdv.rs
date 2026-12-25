use crate::mime;

/// Used when the stem cannot be determined from the URL.
const FALLBACK_STEM: &str = "image";

/// Generates the `Content-Disposition` header value.
///
/// 1. By default, it uses the filename and extension from the URL.
/// 2. `filename` overrides the URL filename.
/// 3. If the URL has no extension, it is determined from `content_type`.
/// 4. `ext` overrides any extension determined from the URL or content type.
/// 5. If the filename is still empty, it uses a fallback stem.
///
/// An empty string means that the argument is not set.
pub fn content_disposition_value(
    url: &str,
    filename: &str,
    ext: &str,
    content_type: &str,
    return_attachment: bool,
) -> String {
    let url_filename = url.rsplit_once('/').map_or(url, |(_, name)| name);
    let (url_stem, url_ext) = match url_filename.rfind('.') {
        Some(dot) => url_filename.split_at(dot),
        None => (url_filename, ""),
    };

    let mut stem = if filename.is_empty() {
        url_stem
    } else {
        filename
    };
    if stem.is_empty() {
        stem = FALLBACK_STEM;
    }

    let ext = if !ext.is_empty() {
        ext
    } else if url_ext.is_empty() && !content_type.is_empty() {
        mime::first_extension_by_type(content_type).unwrap_or_default()
    } else {
        url_ext
    };

    let disposition = if return_attachment {
        "attachment"
    } else {
        "inline"
    };

    format!(
        "{disposition}; filename=\"{}{ext}\"",
        stem.replace('"', "%22")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_disposition_value_cases() {
        // name, url, filename, ext, content_type, return_attachment, expected
        let cases = [
            (
                "BasicURL",
                "http://example.com/test.jpg",
                "",
                "",
                "",
                false,
                "inline; filename=\"test.jpg\"",
            ),
            (
                "EmptyFilename",
                "http://example.com/path/to/",
                "",
                "",
                "",
                false,
                "inline; filename=\"image\"",
            ),
            (
                "EmptyFilenameWithExt",
                "http://example.com/path/to/",
                "",
                ".png",
                "",
                false,
                "inline; filename=\"image.png\"",
            ),
            (
                "EmptyFilenameWithFilenameAndExt",
                "http://example.com/path/to/",
                "example",
                ".png",
                "",
                false,
                "inline; filename=\"example.png\"",
            ),
            (
                "EmptyFilenameWithFilenameOverride",
                "http://example.com/path/to/",
                "example",
                ".jpg",
                "",
                false,
                "inline; filename=\"example.jpg\"",
            ),
            (
                "PresentFilenameWithExtOverride",
                "http://example.com/path/to/face.png",
                "",
                ".jpg",
                "",
                false,
                "inline; filename=\"face.jpg\"",
            ),
            (
                "PresentFilenameWithFilenameOverride",
                "http://example.com/path/to/123.png",
                "face",
                ".jpg",
                "",
                false,
                "inline; filename=\"face.jpg\"",
            ),
            (
                "EmptyFilenameWithFallback",
                "http://example.com/path/to/",
                "",
                ".png",
                "",
                false,
                "inline; filename=\"image.png\"",
            ),
            (
                "AttachmentDisposition",
                "http://example.com/test.jpg",
                "",
                "",
                "",
                true,
                "attachment; filename=\"test.jpg\"",
            ),
            (
                "FilenameWithQuotes",
                "http://example.com/test.jpg",
                "my\"file",
                ".png",
                "",
                false,
                "inline; filename=\"my%22file.png\"",
            ),
            (
                "FilenameWithContentType",
                "http://example.com/test",
                "my\"file",
                "",
                "image/png",
                false,
                "inline; filename=\"my%22file.png\"",
            ),
            (
                "UnknownContentType",
                "http://example.com/test",
                "",
                "",
                "image/x-no-such-type",
                false,
                "inline; filename=\"test\"",
            ),
        ];

        for (name, url, filename, ext, content_type, return_attachment, expected) in cases {
            assert_eq!(
                content_disposition_value(url, filename, ext, content_type, return_attachment),
                expected,
                "{name}"
            );
        }
    }
}
