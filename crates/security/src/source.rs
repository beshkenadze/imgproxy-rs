use imgproxy_base::errctx::Result;

use crate::Checker;
use crate::errors::new_source_url_error;

impl Checker {
    /// Checks that the path has no dot-only segments and that the URL is one
    /// of the allowed sources, if any are configured.
    ///
    /// `url_path` is the percent-decoded path of `full_url`.
    pub fn verify_source_url(&self, full_url: &str, url_path: &str) -> Result<()> {
        if has_dot_only_segment(url_path) {
            return Err(new_source_url_error(
                full_url,
                "path contains a dot-only segment",
            ));
        }

        if !self.is_url_allowed(full_url) {
            return Err(new_source_url_error(full_url, "not in allowed sources"));
        }

        Ok(())
    }

    fn is_url_allowed(&self, full_url: &str) -> bool {
        let allowed = &self.config.allowed_sources;
        allowed.is_empty() || allowed.iter().any(|re| re.is_match(full_url))
    }
}

/// A single dot is not a match, as in Go.
fn has_dot_only_segment(url_path: &str) -> bool {
    url_path
        .split('/')
        .any(|seg| seg.len() > 1 && seg.bytes().all(|b| b == b'.'))
}

// The Go package has no tests for this file.
#[cfg(test)]
mod tests {
    use imgproxy_env::Env;

    use super::*;
    use crate::{Config, SourceUrlError};

    fn checker(allowed_sources: &str) -> Checker {
        let env = Env::from_pairs([("IMGPROXY_ALLOWED_SOURCES", allowed_sources)]);
        Checker::new(Config::load_from_env(&env).unwrap(), &env).unwrap()
    }

    #[test]
    fn dot_only_segments() {
        for (path, expected) in [
            ("/a/b.jpg", false),
            ("/a/./b", false),
            ("/a/../b", true),
            ("/a/.../b", true),
            ("..", true),
            ("/a/..b", false),
            ("", false),
        ] {
            let result = checker("").verify_source_url("http://x/", path);
            assert_eq!(result.is_err(), expected, "{path}");
        }
    }

    #[test]
    fn allowed_sources() {
        let checker = checker("s3://bucket/,http://*.example.com/");

        checker
            .verify_source_url("s3://bucket/a.jpg", "/a.jpg")
            .unwrap();
        checker
            .verify_source_url("http://img.example.com/a.jpg", "/a.jpg")
            .unwrap();

        let err = checker
            .verify_source_url("http://evil.com/a.jpg", "/a.jpg")
            .unwrap_err();
        assert!(err.is::<SourceUrlError>());
        assert_eq!(
            err.to_string(),
            "Source URL is not allowed: http://evil.com/a.jpg (not in allowed sources)"
        );
        assert_eq!(err.status_code(), 404);
        assert_eq!(err.public_message(), "Invalid source URL");
        assert!(!err.should_report());
    }
}
