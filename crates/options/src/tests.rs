use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, UNIX_EPOCH};

use imgproxy_base::errctx;
use serde_json::json;

use super::*;

/// Asserts that `f` panics with the message of a [`TypeMismatchError`].
#[track_caller]
fn assert_mismatch<R>(message: &str, f: impl FnOnce() -> R) {
    let payload = catch_unwind(AssertUnwindSafe(f))
        .err()
        .expect("must panic")
        .downcast::<errctx::Error>()
        .expect("the payload must be an errctx::Error");

    assert!(payload.is::<TypeMismatchError>());
    assert_eq!(payload.to_string(), message);
}

fn s(v: &str) -> String {
    v.to_owned()
}

#[test]
fn get() {
    let o = Options::new();
    o.set("string_key", s("string_value"));
    o.set("bool_key", true);

    assert_eq!(o.get("string_key", s("default_value")), "string_value");
    assert!(o.get("bool_key", false));

    assert_eq!(
        o.get("non_existing_key", s("default_value")),
        "default_value"
    );
    assert!(!o.get("another_non_existing_key", false));

    assert_mismatch(
        "option string_key is alloc::string::String, not i64",
        || o.get("string_key", 42),
    );
    assert_mismatch("option bool_key is bool, not alloc::string::String", || {
        o.get("bool_key", s("not_a_bool"))
    });

    // A panic leaves the options usable.
    o.set("bool_key", false);
    assert!(!o.get("bool_key", true));
}

#[test]
fn append_to_slice() {
    let o = Options::new();
    o.set("slice", vec![1, 2, 3]);

    o.append_to_slice("slice", [4, 5]);
    assert_eq!(o.get("slice", Vec::<i64>::new()), [1, 2, 3, 4, 5]);

    o.append_to_slice("new_slice", [10, 20]);
    assert_eq!(o.get("new_slice", Vec::<i64>::new()), [10, 20]);

    assert_mismatch(
        "option slice is alloc::vec::Vec<i64>, not alloc::vec::Vec<alloc::string::String>",
        || o.append_to_slice("slice", [s("not_an_int")]),
    );
}

#[test]
fn slice_contains() {
    let o = Options::new();
    o.set("slice", vec![s("apple"), s("banana"), s("cherry")]);

    assert!(o.slice_contains("slice", &s("banana")));
    assert!(!o.slice_contains("slice", &s("date")));
    assert!(!o.slice_contains("non_existing_slice", &s("anything")));

    assert_mismatch(
        "option slice is alloc::vec::Vec<alloc::string::String>, not alloc::vec::Vec<i64>",
        || o.slice_contains("slice", &42),
    );
}

#[test]
fn propagate() {
    let o = Options::new();
    o.set("key1", s("value1"));
    o.set("key2", 100);
    o.set("key3", false);

    let child = o.add_child();
    child.set("key1", s("child_value1"));
    child.set("key3", true);

    let grand_child = child.add_child();
    grand_child.set("key2", 300);

    o.propagate("key1");
    o.propagate("key2");

    assert_eq!(child.get("key1", s("")), "value1");
    assert_eq!(child.get("key2", 0), 100);
    assert!(child.get("key3", false));

    assert_eq!(grand_child.get("key1", s("")), "value1");
    assert_eq!(grand_child.get("key2", 0), 100);
    assert!(!grand_child.has("key3"));
}

#[test]
fn delete_from_descendants() {
    let o = Options::new();
    o.set("key1", s("value1"));

    let child = o.add_child();
    child.set("key1", s("child_value1"));
    child.set("key2", 200);

    let grand_child = child.add_child();
    grand_child.set("key1", s("grandchild_value1"));
    grand_child.set("key2", 300);

    o.delete_from_descendants("key1");

    assert_eq!(o.get("key1", s("")), "value1");

    assert!(!child.has("key1"));
    assert_eq!(child.get("key2", 0), 200);

    assert!(!grand_child.has("key1"));
    assert_eq!(grand_child.get("key2", 0), 300);
}

#[test]
fn copy_value() {
    let o = Options::new();
    o.set("key1", 100);
    o.set("key2", 200);
    o.set("key3", 200);

    o.copy_value("key1", "key2");
    assert_eq!(o.get("key2", 0), 100);

    o.copy_value("key1", "key4");
    assert_eq!(o.get("key4", 0), 100);

    o.copy_value("non_existing_key", "key5");
    assert!(!o.has("key5"));

    o.copy_value("another_non_existing_key", "key3");
    assert_eq!(o.get("key3", 0), 200);
}

// The Go cases with int8, int16, int32 and float32 have no counterpart: such
// values cannot be stored.
#[test]
fn get_int() {
    let o = Options::new();
    o.set("int", 42);
    o.set("float", 3.25);
    o.set("string", s("not_an_int"));

    assert_eq!(o.get_int("int", 0), 42);
    assert_eq!(o.get_int("non_existing_key", 100), 100);

    assert_mismatch("option float is f64, not i64", || o.get_int("float", 0));
    assert_mismatch("option string is alloc::string::String, not i64", || {
        o.get_int("string", 0)
    });
}

#[test]
fn get_float() {
    let o = Options::new();
    o.set("float64", 3.25);
    o.set("int", 42);
    o.set("string", s("not_a_float"));

    assert_eq!(o.get_float("float64", 0.0), 3.25);
    assert_eq!(o.get_float("int", 0.0), 42.0);
    assert_eq!(o.get_float("non_existing_key", 1.618), 1.618);

    assert_mismatch("option string is alloc::string::String, not f64", || {
        o.get_float("string", 0.0)
    });
}

#[test]
fn get_string_bool_and_time() {
    let o = Options::new();
    let expires = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    o.set(keys::FILENAME, s("cat"));
    o.set(keys::RAW, true);
    o.set(keys::EXPIRES, expires);

    assert_eq!(o.get_string(keys::FILENAME, ""), "cat");
    assert_eq!(o.get_string("missing", "def"), "def");
    assert!(o.get_bool(keys::RAW, false));
    assert_eq!(o.get_time(keys::EXPIRES), Some(expires));
    assert_eq!(o.get_time("missing"), None);
    assert_mismatch("option raw is bool, not std::time::SystemTime", || {
        o.get_time(keys::RAW)
    });
}

#[test]
fn delete() {
    let o = Options::new();
    o.set("group.a", 1);
    o.set("group.b", 2);
    o.set("grape", 3);

    o.delete_by_prefix("group.");
    assert_eq!(o.map().into_keys().collect::<Vec<_>>(), ["grape"]);

    o.delete("grape");
    o.delete("grape");
    assert!(!o.has("grape"));
}

/// `processing` stores enums that this crate does not know.
#[test]
fn foreign_types() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum ResizeType {
        Fit,
        Fill,
    }

    impl OptionValue for ResizeType {
        fn repr(&self) -> Repr<'_> {
            Repr::Str(
                match self {
                    ResizeType::Fit => "fit",
                    ResizeType::Fill => "fill",
                }
                .into(),
            )
        }
    }

    let o = Options::new();
    assert_eq!(o.get(keys::RESIZING_TYPE, ResizeType::Fit), ResizeType::Fit);

    o.set(keys::RESIZING_TYPE, ResizeType::Fill);
    assert_eq!(
        o.get(keys::RESIZING_TYPE, ResizeType::Fit),
        ResizeType::Fill
    );
    assert_eq!(o.to_string(), "map[resizing_type:fill]");
    assert_eq!(o.to_json(), json!({"resizing_type": "fill"}));
}

#[test]
fn handles_share_values() {
    let o = Options::new();
    let child = o.add_child();

    child.main().set("key", 1);
    assert_eq!(o.clone().get("key", 0), 1);
    assert!(!child.has("key"));

    // A child outlives the handle of its main Options.
    drop(o);
    assert_eq!(child.main().get("key", 0), 1);
}

#[test]
fn add_child_returns_the_existing_child() {
    let o = Options::new();
    assert!(!o.has_child());
    assert!(o.child().is_none());
    assert_eq!(o.descendants().count(), 0);

    o.add_child().set("key", 1);
    assert!(o.has_child());
    assert_eq!(o.add_child().get("key", 0), 1);
    assert_eq!(o.descendants().count(), 1);
}

fn test_options() -> Options {
    let o = Options::new();
    o.set("string_key", s("string_value"));
    o.set("int_key", 42);
    o.set("float_key", 3.25);
    o.set("bool_key", true);
    o.set("group1.key1", s("value1"));
    o.set("group1.key2", 100);
    o.set("group2.key1", false);
    o.set("group2.key2", 2.71);
    o.set("group2.subgroup.key", s("subvalue"));
    o.set("group2.subgroup.num", 256);
    o
}

fn test_nested_options() -> Options {
    let o = test_options();

    let child = o.add_child();
    child.set("string_key", s("child_string_value"));
    child.set("int_key", 84);
    child.set("child_only_key", s("only_in_child"));

    let grand_child = child.add_child();
    grand_child.set("string_key", s("grandchild_string_value"));
    grand_child.set("int_key", 168);
    grand_child.set("grandchild_only_key", s("only_in_grandchild"));

    o
}

#[test]
fn depth() {
    let o = test_nested_options();

    assert_eq!(o.depth(), 0);
    assert_eq!(o.child().unwrap().depth(), 1);
    assert_eq!(o.child().unwrap().child().unwrap().depth(), 2);
}

fn map_json(o: &Options) -> serde_json::Value {
    o.map().into_iter().map(|(k, v)| (k, v.to_json())).collect()
}

#[test]
fn map_without_children() {
    assert_eq!(
        map_json(&test_options()),
        json!({
            "string_key": "string_value",
            "int_key": 42,
            "float_key": 3.25,
            "bool_key": true,
            "group1.key1": "value1",
            "group1.key2": 100,
            "group2.key1": false,
            "group2.key2": 2.71,
            "group2.subgroup.key": "subvalue",
            "group2.subgroup.num": 256,
        })
    );
}

#[test]
fn map_with_children() {
    assert_eq!(
        map_json(&test_nested_options()),
        json!({
            "0.string_key": "string_value",
            "0.int_key": 42,
            "0.float_key": 3.25,
            "0.bool_key": true,
            "0.group1.key1": "value1",
            "0.group1.key2": 100,
            "0.group2.key1": false,
            "0.group2.key2": 2.71,
            "0.group2.subgroup.key": "subvalue",
            "0.group2.subgroup.num": 256,
            "1.string_key": "child_string_value",
            "1.int_key": 84,
            "1.child_only_key": "only_in_child",
            "2.string_key": "grandchild_string_value",
            "2.int_key": 168,
            "2.grandchild_only_key": "only_in_grandchild",
        })
    );
}

#[test]
fn map_of_a_child_starts_at_zero() {
    let child = test_nested_options().child().unwrap();

    assert_eq!(
        child.to_string(),
        "map[0.child_only_key:only_in_child 0.int_key:84 0.string_key:child_string_value \
         1.grandchild_only_key:only_in_grandchild 1.int_key:168 \
         1.string_key:grandchild_string_value]"
    );
}

#[test]
fn nested_map_without_children() {
    assert_eq!(
        test_options().to_json(),
        json!({
            "string_key": "string_value",
            "int_key": 42,
            "float_key": 3.25,
            "bool_key": true,
            "group1": {"key1": "value1", "key2": 100},
            "group2": {
                "key1": false,
                "key2": 2.71,
                "subgroup": {"key": "subvalue", "num": 256},
            },
        })
    );
}

#[test]
fn nested_map_with_children() {
    assert_eq!(
        test_nested_options().to_json(),
        json!({
            "0": {
                "string_key": "string_value",
                "int_key": 42,
                "float_key": 3.25,
                "bool_key": true,
                "group1": {"key1": "value1", "key2": 100},
                "group2": {
                    "key1": false,
                    "key2": 2.71,
                    "subgroup": {"key": "subvalue", "num": 256},
                },
            },
            "1": {
                "string_key": "child_string_value",
                "int_key": 84,
                "child_only_key": "only_in_child",
            },
            "2": {
                "string_key": "grandchild_string_value",
                "int_key": 168,
                "grandchild_only_key": "only_in_grandchild",
            },
        })
    );
}

#[test]
fn nested_map_keeps_empty_levels() {
    let o = Options::new();
    o.add_child().set("key", 1);

    assert_eq!(o.to_json(), json!({"0": {}, "1": {"key": 1}}));
}

#[test]
fn nested_map_group_replaces_a_value() {
    let o = Options::new();
    o.set("a", 1);
    o.set("a.b", 2);

    assert_eq!(o.to_json(), json!({"a": {"b": 2}}));
}

#[test]
fn composed_keys() {
    use keys::*;

    for (key, prefix, suffix) in [
        (EXTEND_ENABLED, PREFIX_EXTEND, SUFFIX_ENABLED),
        (EXTEND_GRAVITY, PREFIX_EXTEND, SUFFIX_GRAVITY),
        (EXTEND_GRAVITY_TYPE, EXTEND_GRAVITY, SUFFIX_TYPE),
        (EXTEND_GRAVITY_X_OFFSET, EXTEND_GRAVITY, SUFFIX_X_OFFSET),
        (EXTEND_GRAVITY_Y_OFFSET, EXTEND_GRAVITY, SUFFIX_Y_OFFSET),
        (
            EXTEND_ASPECT_RATIO_ENABLED,
            PREFIX_EXTEND_ASPECT_RATIO,
            SUFFIX_ENABLED,
        ),
        (
            EXTEND_ASPECT_RATIO_GRAVITY,
            PREFIX_EXTEND_ASPECT_RATIO,
            SUFFIX_GRAVITY,
        ),
        (
            EXTEND_ASPECT_RATIO_GRAVITY_TYPE,
            EXTEND_ASPECT_RATIO_GRAVITY,
            SUFFIX_TYPE,
        ),
        (
            EXTEND_ASPECT_RATIO_GRAVITY_X_OFFSET,
            EXTEND_ASPECT_RATIO_GRAVITY,
            SUFFIX_X_OFFSET,
        ),
        (
            EXTEND_ASPECT_RATIO_GRAVITY_Y_OFFSET,
            EXTEND_ASPECT_RATIO_GRAVITY,
            SUFFIX_Y_OFFSET,
        ),
        (GRAVITY_TYPE, GRAVITY, SUFFIX_TYPE),
        (GRAVITY_X_OFFSET, GRAVITY, SUFFIX_X_OFFSET),
        (GRAVITY_Y_OFFSET, GRAVITY, SUFFIX_Y_OFFSET),
        (CROP_GRAVITY, "crop", SUFFIX_GRAVITY),
        (CROP_GRAVITY_TYPE, CROP_GRAVITY, SUFFIX_TYPE),
        (CROP_GRAVITY_X_OFFSET, CROP_GRAVITY, SUFFIX_X_OFFSET),
        (CROP_GRAVITY_Y_OFFSET, CROP_GRAVITY, SUFFIX_Y_OFFSET),
        (WATERMARK_X_OFFSET, "watermark", SUFFIX_X_OFFSET),
        (WATERMARK_Y_OFFSET, "watermark", SUFFIX_Y_OFFSET),
    ] {
        assert_eq!(key, format!("{prefix}{suffix}"));
    }

    assert_eq!(
        format_quality(imgproxy_imagetype::Type::Webp),
        "format_quality.webp"
    );
}
