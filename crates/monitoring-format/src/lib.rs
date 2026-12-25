//! Port of the Go `monitoring/format` package.

use std::collections::BTreeMap;

use imgproxy_base::errctx::Error;
use imgproxy_options::Repr;

pub fn format_segment_name(name: &str) -> String {
    name.to_lowercase().replace(' ', "_")
}

/// Formats an error category with the concrete type of the error.
pub fn format_err_type(err_type: &str, err: &Error) -> String {
    format!("{err_type}_error ({})", err.error_type())
}

/// A value of the metadata of a span.
#[derive(Clone, Copy, Debug)]
pub enum Field<'a> {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    /// A processing option of another type.
    Option(&'a imgproxy_options::Value),
}

/// Go `setMetadata` of the backends that have flat attributes: a map becomes one
/// for each of its keys. Values of other types are left out.
pub fn flatten_metadata(
    key: &str,
    value: &imgproxy_meta::Value,
    mut set: impl FnMut(String, Field),
) {
    if key.is_empty() {
        return;
    }

    if let Some(map) = value.downcast_ref::<BTreeMap<String, imgproxy_options::Value>>() {
        for (k, v) in map {
            let field = match v.repr() {
                Repr::Bool(v) => Field::Bool(v),
                Repr::Int(v) => Field::Int(v),
                Repr::Float(v) => Field::Float(v),
                _ => Field::Option(v),
            };
            set(format!("{key}.{k}"), field);
        }
        return;
    }

    let field = if let Some(v) = value.downcast_ref::<String>() {
        Field::Str(v)
    } else if let Some(v) = value.downcast_ref::<bool>() {
        Field::Bool(*v)
    } else if let Some(v) = value.downcast_ref::<i64>() {
        Field::Int(*v)
    } else if let Some(v) = value.downcast_ref::<f64>() {
        Field::Float(*v)
    } else {
        return;
    };
    set(key.to_owned(), field);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_names() {
        assert_eq!(format_segment_name("Processing image"), "processing_image");

        let formatted = format_err_type("timeout", &Error::text("boom"));
        assert!(formatted.starts_with("timeout_error ("), "{formatted}");
        assert!(formatted.ends_with("TextError)"), "{formatted}");
    }
}
