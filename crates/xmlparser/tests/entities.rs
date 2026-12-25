use imgproxy_xmlparser::{Directive, EntityMap, Token, parse_entity_map, replace_entities};

fn entity_map(entries: &[(&str, &str)]) -> EntityMap {
    entries
        .iter()
        .map(|(name, value)| (name.as_bytes().to_vec(), value.as_bytes().to_vec()))
        .collect()
}

#[test]
fn parse_entity_map_skips_comments() {
    let nodes = [Token::Directive(Directive {
        data: br#"<!DOCTYPE svg [
		<!ENTITY entity1 "Value1">
		<!ENTITY entity2 'Value2'>
		<!ENTITY entity3 "Value with spaces">
		<!--
			<!ENTITY fake "ShouldNotBeParsed">
		-->
	]>"#
        .to_vec(),
    })];

    assert_eq!(
        parse_entity_map(&nodes),
        Some(entity_map(&[
            ("entity1", "Value1"),
            ("entity2", "Value2"),
            ("entity3", "Value with spaces"),
        ]))
    );
}

#[test]
fn replace_known_entities() {
    let em = entity_map(&[
        ("entity1", "Value1"),
        ("entity2", "Value2"),
        ("entity3", "Value3"),
    ]);

    let input = "
		This is a test string with &entity1;, &entity2;, and &entity3; to be replaced.
		Unknown entity &entity4; should remain unchanged.
		Known entity &entity1; after unknown &entity4; should still replace.
		Incomplete entity &entity1 should also remain unchanged.
	";
    let expected = "
		This is a test string with Value1, Value2, and Value3 to be replaced.
		Unknown entity &entity4; should remain unchanged.
		Known entity Value1 after unknown &entity4; should still replace.
		Incomplete entity &entity1 should also remain unchanged.
	";
    assert_eq!(replace_entities(input.as_bytes(), &em), expected.as_bytes());

    // Corner case with entity at the very start and end
    assert_eq!(&*replace_entities(b"&entity1;", &em), b"Value1");
}
