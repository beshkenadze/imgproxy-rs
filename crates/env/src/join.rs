use std::fmt;

use imgproxy_base::errctx::{Error, Result};

/// Several errors reported as one, a message per line.
#[derive(Debug)]
pub struct JoinError(Vec<Error>);

impl JoinError {
    pub fn errors(&self) -> &[Error] {
        &self.0
    }
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, err) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{err}")?;
        }
        Ok(())
    }
}

impl std::error::Error for JoinError {}

/// Go `errors.Join`: fails with every error among `results`.
pub fn join(results: impl IntoIterator<Item = Result<()>>) -> Result<()> {
    let errors: Vec<Error> = results.into_iter().filter_map(Result::err).collect();

    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::new(JoinError(errors)))
    }
}
