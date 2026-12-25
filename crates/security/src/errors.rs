use std::fmt;

use imgproxy_base::errctx::Error;

macro_rules! text_errors {
    ($($name:ident),*) => {$(
        #[derive(Debug)]
        pub struct $name(String);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl std::error::Error for $name {}
    )*};
}

text_errors!(SignatureError, ImageResolutionError, SourceUrlError);

pub(crate) fn new_signature_error(msg: &str) -> Error {
    Error::new(SignatureError(msg.to_owned()))
        .with_status_code(403)
        .with_public_message("Forbidden")
        .with_should_report(false)
        .with_docs_url("https://docs.imgproxy.net/usage/signing_url")
}

pub(crate) fn new_malformed_signature_error(docs_base_url: Option<&str>) -> Error {
    const MSG: &str = "The signature appears to be a processing option. The signature section should always be present in the URL.";

    Error::new(SignatureError(MSG.to_owned()))
        .with_status_code(403)
        .with_public_message(MSG)
        .with_should_report(false)
        .with_docs_url(
            docs_base_url
                .filter(|url| !url.is_empty())
                .unwrap_or("https://docs.imgproxy.net/usage/processing"),
        )
}

pub(crate) fn new_image_resolution_error(msg: &str) -> Error {
    Error::new(ImageResolutionError(msg.to_owned()))
        .with_status_code(422)
        .with_public_message("Invalid source image")
        .with_should_report(false)
        .with_docs_url("https://docs.imgproxy.net/configuration/options#security")
}

pub(crate) fn new_source_url_error(image_url: &str, reason: &str) -> Error {
    Error::new(SourceUrlError(format!(
        "Source URL is not allowed: {image_url} ({reason})"
    )))
    .with_status_code(404)
    .with_public_message("Invalid source URL")
    .with_should_report(false)
    .with_docs_url("https://docs.imgproxy.net/configuration/options#IMGPROXY_ALLOWED_SOURCES")
}
