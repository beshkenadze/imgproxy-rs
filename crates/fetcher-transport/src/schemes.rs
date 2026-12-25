use crate::Url;

pub const SCHEME_HTTP: &str = "http";
pub const SCHEME_HTTPS: &str = "https";

pub const SCHEME_LOCAL: &str = "local";
pub const SCHEME_S3: &str = "s3";
pub const SCHEME_GCS: &str = "gs";
pub const SCHEME_AZURE: &str = "abs";
pub const SCHEME_SWIFT: &str = "swift";

pub fn is_url_scheme_http(u: &Url) -> bool {
    matches!(u.scheme(), SCHEME_HTTP | SCHEME_HTTPS)
}
