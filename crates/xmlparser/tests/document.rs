//! The expected results come from the Go package, run on the same inputs.

use std::fs;
use std::path::Path;

use imgproxy_xmlparser::{Document, SyntaxError, Token};

fn testdata(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(name)
}

fn write(doc: &Document) -> Vec<u8> {
    let mut buf = Vec::new();
    doc.write_to(&mut buf).unwrap();
    buf
}

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn document_parsing() {
    let golden = fs::read_to_string(testdata("svg-test-suite.golden")).unwrap();
    assert_eq!(golden.lines().count(), 867);

    for line in golden.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let [name, written_hash, replaced_hash] = fields[..] else {
            panic!("bad golden line: {line}");
        };
        let file = fs::File::open(testdata("svg-test-suite").join(name)).unwrap();

        let mut doc1 = Document::new(file).unwrap_or_else(|err| panic!("{name}: {err}"));
        let written = write(&doc1);
        let doc2 = Document::new(written.as_slice()).unwrap();

        assert!(doc1 == doc2, "documents do not match: {name}");
        assert_eq!(format!("{:016x}", fnv1a(&written)), written_hash, "{name}");

        doc1.replace_entities().unwrap();
        let replaced = format!("{:016x}", fnv1a(&write(&doc1)));
        assert_eq!(replaced, replaced_hash, "{name}");
    }
}

#[test]
fn entity_replacement() {
    let svg = br#"<?xml version="1.0"?>
<!DOCTYPE svg [
	<!ENTITY myEntity1 "EntityValue1">
	<!ENTITY myEntity2 'EntityValue2'>
	<!ENTITY myEntity3 '<g>EntityValue3</g>'>
]>
<svg width="100" height="100" xmlns="http://www.w3.org/2000/svg">
	<text x="10" y="20" arg1="Value with &myEntity1;" arg2='&myEntity2;'>
		&myEntity1; and &myEntity2;
	</text>
	&myEntity3;
	<style>
		<![CDATA[
			.textClass { content: "&myEntity1;"; }
		]]>
	</style>
</svg>"#;

    let expected = r#"<?xml version="1.0"?>
<!DOCTYPE svg [
	<!ENTITY myEntity1 "EntityValue1">
	<!ENTITY myEntity2 'EntityValue2'>
	<!ENTITY myEntity3 '<g>EntityValue3</g>'>
]>
<svg width="100" height="100" xmlns="http://www.w3.org/2000/svg">
	<text x="10" y="20" arg1="Value with EntityValue1" arg2="EntityValue2">
		EntityValue1 and EntityValue2
	</text>
	<g>EntityValue3</g>
	<style>
		<![CDATA[
			.textClass { content: "&myEntity1;"; }
		]]>
	</style>
</svg>"#;

    let mut doc = Document::new(&svg[..]).unwrap();
    doc.replace_entities().unwrap();
    assert_eq!(String::from_utf8(write(&doc)).unwrap(), expected);

    // The <g> element from the entity replacement is re-parsed as a proper node
    let svg_node = doc.child_nodes().find(|n| n.name == "svg").unwrap();
    let g_node = svg_node.child_nodes().find(|n| n.name == "g").unwrap();
    let Token::Text(text) = &g_node.children[0] else {
        panic!("first child of <g> is not a text");
    };
    assert_eq!(text.data, b"EntityValue3");
}

type Case = (&'static [u8], Result<&'static [u8], &'static str>);

#[rustfmt::skip]
const EDGE_CASES: &[Case] = &[
    (b"", Ok(b"")),
    (b"abc", Ok(b"abc")),
    (b"<", Err("unexpected EOF (line 1)")),
    (b"<a", Err("unexpected EOF (line 1)")),
    (b"<a ", Err("unexpected EOF (line 1)")),
    (b"<a b", Err("unexpected EOF (line 1)")),
    (b"<a b=", Err("unexpected EOF (line 1)")),
    (b"<a b=\"1", Err("unexpected EOF (line 1)")),
    (b"<a/", Err("unexpected EOF (line 1)")),
    (b"</", Err("unexpected EOF (line 1)")),
    (b"</a", Err("unexpected EOF (line 1)")),
    (b"<!-", Err("unexpected EOF (line 1)")),
    (b"<!--x", Err("unexpected EOF (line 1)")),
    (b"<![CDATA[x", Err("unexpected EOF (line 1)")),
    (b"<!DOCTYPE x", Err("unexpected EOF (line 1)")),
    (b"<?xml ", Err("unexpected EOF (line 1)")),
    (b"< a>", Err("expected name after < (line 1)")),
    (b"\n<a\n/\n>", Err("expected '>' at the end of self-closing tag, got '\\n' (line 4)")),
    (b"<a/\xff>", Err("expected '>' at the end of self-closing tag, got 'ÿ' (line 1)")),
    (b"<a/\xa0>", Err("expected '>' at the end of self-closing tag, got '\\u00a0' (line 1)")),
    (b"<a/'>", Err("expected '>' at the end of self-closing tag, got '\\'' (line 1)")),
    (b"</ a>", Err("expected name after </ (line 1)")),
    (b"</a b>", Err("expected '>' at the end of end element, got 'b' (line 1)")),
    (b"<a =>", Err("expected attribute name (line 1)")),
    (b"<? x?>", Err("expected target name after <? (line 1)")),
    (b"<!-x->", Err("invalid sequence <!- not part of <!-- (line 1)")),
    (b"<![CDAT[x]]>", Err("invalid sequence <![ not part of <![CDATA[ (line 1)")),
    (b"<!ELEMENT>", Err("invalid sequence <! not part of <!DOCTYPE, <!--, or <![CDATA[ (line 1)")),
    (b"<!DOCTYPE a ]>", Err("unexpected ']' in directive (line 1)")),
    (b"<!DOCTYPE a [[]>", Err("nested '[' in directive (line 1)")),
    (b"<!DOCTYPE a <>", Err("unexpected '<' in directive (line 1)")),
    (b"<!DOCTYPE a [\"]>\" <]>", Ok(b"<!DOCTYPE a [\"]>\" <]>")),
    (b"</a>", Err("malformed XML: unexpected closing tag </a> while no elements are opened")),
    (b"<a></b>", Err("malformed XML: unexpected closing tag </b> for opened <a> element")),
    (b"<a></a></a>", Err("malformed XML: unexpected closing tag </a> while no elements are opened")),
    (b"<a><b>", Ok(b"<a><b/></a>")),
    (b"<a></a>", Ok(b"<a/>")),
    (b"<a  b = 'x' c d=5% />", Err("expected attribute name (line 1)")),
    (b"<a  b = 'x' c d=5 />", Ok(b"<a b=\"x\" c=\"\" d=\"5\"/>")),
    (b"<a b='\"' c=\"'\" d='\"&apos;'/>", Ok(b"<a b='\"' c=\"'\" d='\"&apos;'/>")),
    (b"<a b='1' b='2'/>", Ok(b"<a b=\"1\" b=\"2\"/>")),
    (b"<a\xff=\"\xfe\">\xfd</a\xff>", Err("expected attribute name (line 1)")),
    (b"<?xml?><?a b?><?a\"b\"?>", Ok(b"<?xml?><?a b?><?a \"b\"?>")),
    (b"<!-->--><!--->-->", Ok(b"<!-->--><!--->-->")),
    (b"<?xml version='1.0' encoding='latin1' standalone='yes'?><a>\xe9</a>", Ok(b"<?xml version='1.0' encoding=\"UTF-8\" standalone='yes'?><a>\xc3\xa9</a>")),
    (b"<?xml encoding='UTF-16'?>\xe9", Ok(b"<?xml encoding=\"UTF-8\"?>\xe9")),
    (b"<?xml encoding='nope'?><a/>", Err("can't create reader for encoding \"nope\": unsupported charset: \"nope\"")),
    (b"<?xml encoding=''?>", Ok(b"<?xml encoding=''?>")),
    (b"<?xml encoding=\"koi8-r\"?>\xc1<?xml encoding=\"latin1\"?>\xc1", Ok(b"<?xml encoding=\"UTF-8\"?>\xd0\xb0<?xml encoding=\"UTF-8\"?>\xc3\x90\xc2\xb0")),
    (b"\xef\xbb\xbf<a/>", Ok(b"<a/>")),
    (b"\xff\xfe<\x00a\x00/\x00>\x00", Ok(b"<a/>")),
    (b"\xfe\xff\x00<\x00a\x00/\x00>\xdc", Ok(b"<a/>\xef\xbf\xbd")),
    (b"\xff\xfe<", Err("unexpected EOF (line 1)")),
    (b"\xff\xfe\x00\x00<\x00\x00\x00", Err("can't create reader for encoding \"utf-32le\": unsupported charset: \"utf-32le\"")),
    (b"\x00\x00\xfe\xff\x00\x00\x00<", Err("can't create reader for encoding \"utf-32be\": unsupported charset: \"utf-32be\"")),
    (b"<!DOCTYPE a [<!ENTITY e '<b>&f;'><!ENTITY f 'x'>]><a c='&e;'>&e;&f;&g;</a>", Ok(b"<!DOCTYPE a [<!ENTITY e '<b>&f;'><!ENTITY f 'x'>]><a c=\"<b>&f;\"><b>&f;x&g;</b></a>")),
    (b"<!DOCTYPE a [<!ENTITY e '</b>'>]><a>&e;</a>", Err("malformed XML: unexpected closing tag </b> while no elements are opened")),
    (b"<!DOCTYPE a [<!ENTITY e '<b'>]><a>\n&e;</a>", Err("unexpected EOF (line 2)")),
    (b"<!DOCTYPE a [<!ENTITY e \"\"''\"\"><!-- <!ENTITY f 'x'> -->]><a>&e;&f;</a>", Ok(b"<!DOCTYPE a [<!ENTITY e \"\"''\"\"><!-- <!ENTITY f 'x'> -->]><a>&e;&f;</a>")),
    (b"<!DOCTYPE a [<!ENTITY e \"''\">]><a>x&e;y</a>", Ok(b"<!DOCTYPE a [<!ENTITY e \"''\">]><a>xy</a>")),
    (b"<!DOCTYPE a [<!ENTITY\x0be 'x'>]><a>&e;</a>", Ok(b"<!DOCTYPE a [<!ENTITY\x0be 'x'>]><a>&e;</a>")),
    (b"<a \xff=\"\xfe\">\xfd</a>", Ok(b"<a \xff=\"\xfe\">\xfd</a>")),
];

#[test]
fn edge_cases_match_go() {
    for (input, expected) in EDGE_CASES {
        let input_str = input.escape_ascii();
        let result = Document::new(*input).and_then(|mut doc| {
            doc.replace_entities()?;
            Ok(write(&doc))
        });

        match (result, expected) {
            (Ok(output), Ok(expected)) => assert_eq!(
                output.escape_ascii().to_string(),
                expected.escape_ascii().to_string(),
                "{input_str}"
            ),
            (Err(err), Err(expected)) => {
                assert_eq!(err.to_string(), *expected, "{input_str}");
                if err.is::<SyntaxError>() {
                    assert_eq!(err.status_code(), 422);
                    assert_eq!(err.public_message(), "SVG syntax error");
                } else {
                    assert_eq!(err.status_code(), 500);
                }
            }
            (result, _) => panic!("{input_str}: unexpected {result:?}"),
        }
    }
}

#[test]
fn filters_children() {
    let mut doc = Document::new(&b"<!DOCTYPE a>t<a><b/>x<c/></a><d/>"[..]).unwrap();

    doc.filter_children(|child| !matches!(child, Token::Directive(_)));
    doc.filter_child_nodes(|node| {
        node.filter_child_nodes(|child| child.name != "b");
        node.name != "d"
    });

    assert_eq!(write(&doc), b"t<a>x<c/></a>");
}

/// Go handles this with growable stacks; recursion would abort the process.
#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    const DEPTH: usize = 200_000;
    let nested = [
        "<!DOCTYPE a [<!ENTITY e 'x'>]>",
        &"<a>".repeat(DEPTH),
        "&e;",
        &"</a>".repeat(DEPTH),
    ]
    .concat();

    let mut doc = Document::new(nested.as_bytes()).unwrap();
    doc.replace_entities().unwrap();

    assert!(write(&doc) == nested.replace("&e;", "x").as_bytes());
}

#[test]
fn many_encoding_declarations_do_not_overflow_the_stack() {
    let input = "<?xml encoding='latin1'?>".repeat(5_000);

    let doc = Document::new(input.as_bytes()).unwrap();

    assert_eq!(doc.children.len(), 5_000);
}

/// Every declaration at least doubles the size of the text after it, so
/// converting more than the parser reads would exhaust the memory.
#[test]
fn stacked_encodings_convert_only_what_is_read() {
    let mut input = "<?xml encoding='latin1'?>".repeat(65).into_bytes();
    input.extend_from_slice(b"< a>\xE9");

    let err = Document::new(input.as_slice()).unwrap_err();

    assert_eq!(err.to_string(), "expected name after < (line 1)");
}
