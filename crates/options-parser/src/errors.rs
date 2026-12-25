use std::fmt;

use imgproxy_base::errctx::Error;

const DOCS_URL: &str = "https://docs.imgproxy.net/usage/processing";

macro_rules! text_errors {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Debug)]
        pub struct $name(String);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl std::error::Error for $name {}
    )+};
}

text_errors!(
    InvalidUrlError,
    UnknownOptionError,
    ForbiddenOptionError,
    OptionArgumentError,
    SecurityOptionsError,
);

fn with_context(
    err: impl std::error::Error + Send + Sync + 'static,
    status_code: u16,
    docs_url: String,
) -> Error {
    Error::new(err)
        .with_status_code(status_code)
        .with_public_message("Invalid URL")
        .with_docs_url(docs_url)
        .with_should_report(false)
}

pub(crate) fn new_invalid_url_error(msg: impl Into<String>) -> Error {
    with_context(InvalidUrlError(msg.into()), 404, DOCS_URL.to_owned())
}

pub(crate) fn new_unknown_option_error(kind: &str, opt: &str) -> Error {
    let msg = format!("Unknown {kind} option {opt}");
    with_context(UnknownOptionError(msg), 404, DOCS_URL.to_owned())
}

pub(crate) fn new_forbidden_option_error(kind: &str, opt: &str) -> Error {
    let msg = format!("Forbidden {kind} option {opt}");
    with_context(ForbiddenOptionError(msg), 404, DOCS_URL.to_owned())
}

pub(crate) fn new_option_argument_error(key: &str, msg: impl Into<String>) -> Error {
    let docs_url = format!("{DOCS_URL}#{}", error_key(key));
    with_context(OptionArgumentError(msg.into()), 404, docs_url)
}

pub(crate) fn new_security_options_error() -> Error {
    let msg = "Security processing options are not allowed".to_owned();
    with_context(SecurityOptionsError(msg), 403, DOCS_URL.to_owned())
}

pub(crate) fn new_invalid_args_error(key: &str, args: &[String]) -> Error {
    let msg = format!("Invalid {key} arguments: [{}]", args.join(" "));
    new_option_argument_error(key, msg)
}

pub(crate) fn new_invalid_argument_error(key: &str, arg: &str, expected: &[&str]) -> Error {
    let mut msg = format!("Invalid {key}: {arg}");
    if !expected.is_empty() {
        msg += &format!(" (expected {})", expected.join(", "));
    }

    new_option_argument_error(key, msg)
}

/// The anchor of the option in the documentation.
fn error_key(key: &str) -> String {
    let group = key.split('.').next().unwrap_or_default();
    group.replace('_', "-")
}
