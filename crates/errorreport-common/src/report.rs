use std::collections::HashMap;
use std::error::Error as StdError;
use std::sync::Arc;

use http::Request;
use imgproxy_base::errctx::Error;
use imgproxy_meta::Value as MetaValue;
use imgproxy_options::{NestedMap, Options};
use serde_json::{Map, Value};

/// The arguments of a reporter's `report`, on their way to the delivery thread.
pub struct Report {
    pub err: Error,
    pub req: Option<Arc<Request<()>>>,
    pub meta: HashMap<String, MetaValue>,
}

impl Report {
    pub fn new(
        err: &Error,
        req: Option<&Arc<Request<()>>>,
        meta: &HashMap<String, MetaValue>,
    ) -> Self {
        Self {
            err: err.clone(),
            req: req.cloned(),
            meta: meta.clone(),
        }
    }

    /// The metadata as JSON.
    pub fn meta_json(&self) -> Map<String, Value> {
        self.meta
            .iter()
            .map(|(key, value)| (key.clone(), meta_value_json(key, value)))
            .collect()
    }
}

fn meta_value_json(key: &str, value: &MetaValue) -> Value {
    if let Some(value) = value.downcast_ref::<String>() {
        return value.as_str().into();
    }
    if let Some(value) = value.downcast_ref::<NestedMap>() {
        return value
            .iter()
            .map(|(k, v)| (k.clone(), v.to_json()))
            .collect();
    }
    if let Some(value) = value.downcast_ref::<Options>() {
        return value.to_json();
    }
    if let Some(value) = value.downcast_ref::<Value>() {
        return value.clone();
    }

    // The request path stores only strings and options.
    tracing::debug!("Metadata of an unknown type is not reported: {key}");
    Value::Null
}

/// One error of a chain.
#[derive(Debug, PartialEq, Eq)]
pub struct Cause {
    pub type_name: String,
    pub message: String,
}

/// Longer chains are cut, as in the Sentry SDK.
const MAX_CAUSES: usize = 100;

/// `err` and what it wraps, the outermost error first: what the Go SDKs find
/// with `Unwrap`.
///
/// The first error has the type of the inner one, as Go's `errctx.ErrorType`.
/// Rust does not tell the type of a source, so its name is taken from its
/// `Debug` output, as the Sentry SDK does.
pub fn error_chain(err: &Error) -> Vec<Cause> {
    let mut chain = vec![Cause {
        type_name: err.error_type().to_owned(),
        message: err.to_string(),
    }];

    let inner = err.inner();

    // A type of the port has the context embedded in Go: the error is the
    // wrapper itself. A foreign type is wrapped with `errctx.Wrap`.
    if !err.error_type().starts_with("imgproxy_") {
        chain.push(Cause {
            type_name: err.error_type().to_owned(),
            message: inner.to_string(),
        });
    }

    let mut next = inner.source();
    while let Some(cause) = next
        && chain.len() <= MAX_CAUSES
    {
        chain.push(Cause {
            type_name: type_from_debug(cause),
            message: cause.to_string(),
        });
        next = cause.source();
    }

    chain
}

fn type_from_debug(err: &dyn StdError) -> String {
    let debug = format!("{err:?}");
    let name = debug
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .next()
        .unwrap_or_default();

    if name.is_empty() {
        "error".to_owned()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use super::*;

    #[derive(Debug)]
    struct Outer(Inner);
    #[derive(Debug)]
    struct Inner;

    impl fmt::Display for Outer {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "outer: {}", self.0)
        }
    }
    impl fmt::Display for Inner {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("inner")
        }
    }
    impl StdError for Outer {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            Some(&self.0)
        }
    }
    impl StdError for Inner {}

    fn messages(err: &Error) -> Vec<String> {
        error_chain(err).into_iter().map(|c| c.message).collect()
    }

    #[test]
    fn chain_of_a_text_error_is_the_error() {
        let chain = error_chain(&Error::text("boom").with_prefix("prefix"));
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].message, "prefix: boom");
        assert_eq!(chain[0].type_name, "imgproxy_base::errctx::TextError");
    }

    #[test]
    fn chain_follows_the_sources() {
        // `Outer` is a type of an `imgproxy_*` crate: not wrapped again.
        let err = Error::new(Outer(Inner)).with_prefix("prefix");
        assert_eq!(messages(&err), ["prefix: outer: inner", "inner"]);
        assert_eq!(error_chain(&err)[1].type_name, "Inner");
    }

    #[test]
    fn chain_repeats_a_foreign_error() {
        let parse = "x".parse::<i32>().unwrap_err();
        let err = Error::new(parse).with_prefix("prefix");
        assert_eq!(
            messages(&err),
            [
                "prefix: invalid digit found in string",
                "invalid digit found in string"
            ]
        );
        assert_eq!(
            error_chain(&err)[1].type_name,
            "core::num::error::ParseIntError"
        );
    }

    #[test]
    fn metadata_becomes_json() {
        let options = Options::new();
        options.set("crop.width", 10_i64);

        let meta: HashMap<String, MetaValue> = HashMap::from([
            ("Request ID".to_owned(), Arc::new("abc".to_owned()) as _),
            ("Options".to_owned(), Arc::new(options.nested_map()) as _),
            ("Other".to_owned(), Arc::new(1_u8) as _),
        ]);
        let report = Report::new(&Error::text("boom"), None, &meta);

        assert_eq!(
            Value::Object(report.meta_json()),
            serde_json::json!({
                "Request ID": "abc",
                "Options": {"crop": {"width": 10}},
                "Other": null,
            })
        );
    }
}
