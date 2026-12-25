use imgproxy_logger::{Attr, Value};
use imgproxy_options::{Nested, NestedMap, Options, Repr};

/// Go `Options.LogValue`: the value of the `processing_options` log attribute.
pub fn options_log_value(o: &Options) -> Value {
    group(&o.nested_map())
}

fn group(m: &NestedMap) -> Value {
    Value::Group(
        m.iter()
            .map(|(key, node)| Attr::new(key.clone(), node_value(node)))
            .collect(),
    )
}

fn node_value(node: &Nested) -> Value {
    let value = match node {
        Nested::Map(m) => return group(m),
        Nested::Value(value) => value,
    };

    match value.repr() {
        Repr::Bool(v) => Value::Bool(v),
        Repr::Int(v) => Value::Int(v),
        Repr::Float(v) => Value::Float(v),
        Repr::Str(v) => Value::String(v.into_owned()),
        Repr::Time(v) => Value::Time(v),
        Repr::Other(text) => Value::Any {
            text,
            json: value.to_json().to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use imgproxy_options::keys;

    use super::*;

    #[test]
    fn options_become_nested_groups() {
        let o = Options::new();
        o.set("b.y", 1.5);
        o.set("b.x", 2);
        o.set(keys::FILENAME, "name".to_owned());
        o.set("a", vec![1, 2]);

        let expected = Value::Group(vec![
            Attr::new(
                "a",
                Value::Any {
                    text: "[1 2]".to_owned(),
                    json: "[1,2]".to_owned(),
                },
            ),
            Attr::new("b", vec![Attr::new("x", 2_i64), Attr::new("y", 1.5)]),
            Attr::new("filename", "name"),
        ]);
        assert_eq!(options_log_value(&o), expected);
    }
}
