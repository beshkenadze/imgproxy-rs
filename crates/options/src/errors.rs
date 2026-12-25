use std::fmt;

use imgproxy_base::errctx;

#[derive(Debug)]
pub struct TypeMismatchError(String);

impl fmt::Display for TypeMismatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TypeMismatchError {}

pub(crate) fn new_type_mismatch_error(key: &str, exp: &str, got: &str) -> errctx::Error {
    errctx::Error::new(TypeMismatchError(format!(
        "option {key} is {exp}, not {got}"
    )))
}
