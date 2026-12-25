use imgproxy_xmlparser::{Attribute, Attributes};

fn attrs(items: &[(&str, &str)]) -> Attributes {
    Attributes::new(
        items
            .iter()
            .map(|(name, value)| Attribute {
                name: (*name).into(),
                value: value.as_bytes().to_vec(),
            })
            .collect(),
    )
}

fn dump(attrs: &Attributes) -> Vec<String> {
    attrs
        .iter()
        .map(|a| format!("{}={}", a.name, a.value.escape_ascii()))
        .collect()
}

#[test]
fn gets_sets_and_deletes() {
    let mut a = Attributes::default();
    assert!(a.is_empty());

    a.set("x", "1");
    a.set("y", "2");
    a.set("x", "3");
    assert_eq!(dump(&a), ["x=3", "y=2"]);
    assert_eq!(a.get("x"), Some(&b"3"[..]));

    a.delete("x");
    a.delete("missing");
    assert!(!a.has("x"));
    assert_eq!(dump(&a), ["y=2"]);
}

#[test]
fn sorts() {
    let mut a = attrs(&[("c", "1"), ("a", "2"), ("b", "3")]);
    a.sort(|x, y| x.name.cmp(&y.name));

    assert_eq!(dump(&a), ["a=2", "b=3", "c=1"]);
    assert_eq!(a.get("c"), Some(&b"1"[..]));
}

/// In Go the lookup map points to the last duplicate only.
#[test]
fn duplicates_behave_like_the_go_slice_and_map() {
    let mut a = attrs(&[("x", "1"), ("x", "2"), ("y", "3")]);
    assert_eq!(a.len(), 3);
    assert_eq!(a.get("x"), Some(&b"2"[..]));

    a.set("x", "4");
    assert_eq!(dump(&a), ["x=1", "x=4", "y=3"]);

    a.delete("x");
    assert!(!a.has("x"));
    assert_eq!(dump(&a), ["x=1", "y=3"]);

    a.set("x", "5");
    assert_eq!(dump(&a), ["x=1", "y=3", "x=5"]);
}

#[test]
fn filter_unindexes_the_name_of_a_removed_duplicate() {
    let mut a = attrs(&[("x", "1"), ("x", "2"), ("y", "3")]);
    a.filter(|attr| attr.value != b"1");

    assert_eq!(dump(&a), ["x=2", "y=3"]);
    assert!(!a.has("x"));
    assert!(a.has("y"));
}
