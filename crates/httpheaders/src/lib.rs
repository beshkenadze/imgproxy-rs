//! Port of the top-level Go `httpheaders` package: header names and helpers.
//!
//! The names keep the Go spelling because some of them end up in header
//! values (`Vary`). `http::HeaderMap` accepts them in any case.

mod cdv;
mod conditional;
mod copy;
mod http_time;
mod mime;
mod sniff;

pub use cdv::content_disposition_value;
pub use conditional::{
    compare_etag, compare_etag_value, compare_last_modified, compare_last_modified_value,
    unquote_etag,
};
pub use copy::{copy, copy_all, copy_from_request, copy_to_request};
pub use http_time::{parse_http_time, parse_time_format};
pub use sniff::{SNIFF_LEN, detect_content_type};

pub const ACCEPT: &str = "Accept";
pub const ACCEPT_CHARSET: &str = "Accept-Charset";
pub const ACCEPT_ENCODING: &str = "Accept-Encoding";
pub const ACCEPT_LANGUAGE: &str = "Accept-Language";
pub const ACCEPT_RANGES: &str = "Accept-Ranges";
pub const ACCESS_CONTROL_ALLOW_CREDENTIALS: &str = "Access-Control-Allow-Credentials";
pub const ACCESS_CONTROL_ALLOW_HEADERS: &str = "Access-Control-Allow-Headers";
pub const ACCESS_CONTROL_ALLOW_METHODS: &str = "Access-Control-Allow-Methods";
pub const ACCESS_CONTROL_ALLOW_ORIGIN: &str = "Access-Control-Allow-Origin";
pub const ACCESS_CONTROL_MAX_AGE: &str = "Access-Control-Max-Age";
pub const AGE: &str = "Age";
pub const ALT_SVC: &str = "Alt-Svc";
pub const AUTHORIZATION: &str = "Authorization";
pub const CACHE_CONTROL: &str = "Cache-Control";
pub const CF_CONNECTING_IP: &str = "CF-Connecting-IP";
pub const CONNECTION: &str = "Connection";
pub const CONTENT_DISPOSITION: &str = "Content-Disposition";
pub const CONTENT_ENCODING: &str = "Content-Encoding";
pub const CONTENT_LANGUAGE: &str = "Content-Language";
pub const CONTENT_LENGTH: &str = "Content-Length";
pub const CONTENT_RANGE: &str = "Content-Range";
pub const CONTENT_SECURITY_POLICY: &str = "Content-Security-Policy";
pub const CONTENT_SECURITY_POLICY_REPORT_ONLY: &str = "Content-Security-Policy-Report-Only";
pub const CONTENT_TYPE: &str = "Content-Type";
pub const COOKIE: &str = "Cookie";
pub const DATE: &str = "Date";
pub const DNT: &str = "Dnt";
pub const DPR: &str = "Dpr";
pub const ETAG: &str = "ETag";
pub const EXPECT: &str = "Expect";
pub const EXPECT_CT: &str = "Expect-Ct";
pub const EXPIRES: &str = "Expires";
pub const FORWARDED: &str = "Forwarded";
pub const HOST: &str = "Host";
pub const IF_MATCH: &str = "If-Match";
pub const IF_MODIFIED_SINCE: &str = "If-Modified-Since";
pub const IF_NONE_MATCH: &str = "If-None-Match";
pub const IF_UNMODIFIED_SINCE: &str = "If-Unmodified-Since";
pub const KEEP_ALIVE: &str = "Keep-Alive";
pub const LAST_MODIFIED: &str = "Last-Modified";
pub const LINK: &str = "Link";
pub const LOCATION: &str = "Location";
pub const ORIGIN: &str = "Origin";
pub const PRAGMA: &str = "Pragma";
pub const RANGE: &str = "Range";
pub const REFERER: &str = "Referer";
pub const REQUEST_ID: &str = "Request-Id";
pub const RETRY_AFTER: &str = "Retry-After";
pub const SEC_CH_DPR: &str = "Sec-Ch-Dpr";
pub const SEC_CH_WIDTH: &str = "Sec-Ch-Width";
pub const SERVER: &str = "Server";
pub const SET_COOKIE: &str = "Set-Cookie";
pub const STRICT_TRANSPORT_SECURITY: &str = "Strict-Transport-Security";
pub const UPGRADE: &str = "Upgrade";
pub const USER_AGENT: &str = "User-Agent";
pub const VARY: &str = "Vary";
pub const VIA: &str = "Via";
pub const WIDTH: &str = "Width";
pub const WWW_AUTHENTICATE: &str = "Www-Authenticate";
pub const X_AMZN_REQUEST_CONTEXT_HEADER: &str = "x-amzn-request-context";
pub const X_AMZ_META_ECL: &str = "X-Amz-Meta-X-Amz-Unencrypted-Content-Length";
pub const X_CONTENT_TYPE_OPTIONS: &str = "X-Content-Type-Options";
pub const X_FORWARDED_FOR: &str = "X-Forwarded-For";
pub const X_FORWARDED_HOST: &str = "X-Forwarded-Host";
pub const X_FORWARDED_PORT: &str = "X-Forwarded-Port";
pub const X_FORWARDED_PROTO: &str = "X-Forwarded-Proto";
pub const X_FRAME_OPTIONS: &str = "X-Frame-Options";
pub const X_MS_RANGE: &str = "X-MS-Range";
pub const X_ORIGIN_WIDTH: &str = "X-Origin-Width";
pub const X_ORIGIN_HEIGHT: &str = "X-Origin-Height";
pub const X_REAL_IP: &str = "X-Real-IP";
pub const X_REQUEST_ID: &str = "X-Request-ID";
pub const X_RESULT_WIDTH: &str = "X-Result-Width";
pub const X_RESULT_HEIGHT: &str = "X-Result-Height";
pub const X_ORIGIN_CONTENT_LENGTH: &str = "X-Origin-Content-Length";
