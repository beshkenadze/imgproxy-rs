//! Port of the Go `net/http/cookiejar` package and of the cookie parsing of
//! `net/http` that it needs.

mod cookie;
mod jar;

pub use cookie::{Cookie, read_cookies, read_set_cookies};
pub use jar::{Jar, PublicSuffix, Target};
