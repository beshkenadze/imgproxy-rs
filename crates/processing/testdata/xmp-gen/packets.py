import pathlib, sys

out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)

RDF = 'xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"'
DC = 'xmlns:dc="http://purl.org/dc/elements/1.1/"'
XR = 'xmlns:xmpRights="http://ns.adobe.com/xap/1.0/rights/"'
CC = 'xmlns:cc="http://creativecommons.org/ns#"'
XMP = 'xmlns:xmp="http://ns.adobe.com/xap/1.0/"'


def doc(body, meta=True, rdf=RDF):
    s = f'<rdf:RDF {rdf}>{body}</rdf:RDF>'
    if meta:
        s = f'<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Test">{s}</x:xmpmeta>'
    return s


def desc(body="", attrs="", ns=DC):
    return f'<rdf:Description rdf:about="" {ns} {attrs}>{body}</rdf:Description>'


SEQ = '<dc:creator><rdf:Seq><rdf:li>John "A" &lt;B&gt; &amp; \'C\'</rdf:li></rdf:Seq></dc:creator>'
cases = {
    "typical": '<?xpacket begin="\ufeff" id="W5M0MpCehiHzreSzNTczkc9d"?>\n'
    + doc(
        "\n "
        + desc(
            "\n  " + SEQ
            + '\n  <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Secret</rdf:li></rdf:Alt></dc:title>'
            + '<dc:rights><rdf:Alt><rdf:li xml:lang="x-default">\u00a9 2024\r\nJohn</rdf:li></rdf:Alt></dc:rights>'
            + "<xmpRights:WebStatement>https://example.com/</xmpRights:WebStatement>",
            'xmp:CreatorTool="Tool" xmpRights:Marked="True" dc:format="image/jpeg" cc:license="L"',
            f"{DC} {XR} {CC} {XMP}",
        )
        + "\n"
    )
    + '\n<?xpacket end="w"?>\n',
    "no-meta": doc(desc(SEQ), meta=False),
    "xml-decl": '<?xml version="1.0" encoding="UTF-8"?>' + doc(desc(SEQ)),
    "xml-decl-latin1": '<?xml version="1.0" encoding="ISO-8859-1"?>' + doc(desc(SEQ)),
    "xml-decl-version": '<?xml version="1.1"?>' + doc(desc(SEQ)),
    "only-other": doc(desc("<dc:title>a</dc:title>", 'dc:format="x"')),
    "only-xmp": doc(desc("", 'xmp:Rating="5"', XMP)),
    "attrs": doc(desc("", 'dc:creator="tab&#9;nl&#10;cr&#xD;a\tb\nc" dc:rights="&quot;&apos;"')),
    "attr-empty": doc(desc("", 'dc:creator=""')),
    "attr-order": doc(desc("", 'dc:rights="1" dc:creator="2" dc:publisher="3"')),
    "attr-single-quotes": doc(desc("", "dc:creator = 'a \"b\"'dc:rights='c'")),
    "attr-duplicate": doc(desc("", 'dc:rights="1" dc:rights="2"')),
    "two-descriptions": doc(
        desc(SEQ).replace('about=""', 'about="uuid:1"')
        + desc("<dc:creator>second</dc:creator><xmpRights:Owner>o</xmpRights:Owner>", "", f"{DC} {XR}").replace(
            'about=""', 'about="uuid:2 &amp;"'
        )
    ),
    "other-prefix": doc(desc("<d:creator>x</d:creator>", "", 'xmlns:d="http://purl.org/dc/elements/1.1/"')),
    "wrong-uri": doc(desc("<dc:creator>x</dc:creator>", "", 'xmlns:dc="urn:other"')),
    "ns-on-rdf": doc(desc(SEQ, "", ""), rdf=f"{RDF} {DC}"),
    "ns-on-rdf-and-desc": doc(desc(SEQ + "<cc:a>1</cc:a>", "", DC), rdf=f"{RDF} {CC}"),
    "ns-on-child": doc(desc(f"<cc:license {CC}>x</cc:license>")),
    "ns-on-nested": doc(desc(f'<dc:creator><cc:license {CC} cc:a="q">x</cc:license></dc:creator>')),
    "ns-on-nested-slash": doc(
        desc('<dc:creator><a:b xmlns:a="http://e.com/ns/foo/" a:x="1" a:y="2"><a:c a:z="3"/></a:b><a:b xmlns:a="http://e.com/xmlfoo" a:x="1"/></dc:creator>')
    ),
    "ns-on-nested-clash": doc(
        desc('<dc:creator><a:b xmlns:a="http://e.com/foo" xmlns:b="http://f.com/foo" a:x="1" b:y="2"><a:c b:z="3" xmlns:c="http://g.com/foo" c:q="4"/></a:b></dc:creator>')
    ),
    "default-ns": doc(desc('<dc:creator><b xmlns="urn:q" a="1"><c/></b></dc:creator>')),
    "default-ns-desc": doc(desc("<creator>x</creator>", "", 'xmlns="http://purl.org/dc/elements/1.1/"')),
    "default-ns-rdf": f'<RDF xmlns="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><Description {DC}>{SEQ.replace("rdf:", "")}</Description></RDF>',
    "undeclared": doc(desc("<foo:bar>x</foo:bar>")),
    "undeclared-nested": doc(desc('<dc:creator foo:a="1"><foo:bar>x</foo:bar></dc:creator>')),
    "undeclared-dc": doc(desc("<dc:creator>x</dc:creator>", "", "")),
    "removed-ns-used": doc(
        desc('<xmp:A>1</xmp:A><dc:creator xmp:q="1"><xmp:B>2</xmp:B></dc:creator>', "", f"{DC} {XMP}")
    ),
    "unremoved-ns-used": doc(desc('<dc:creator xmp:q="1"><xmp:B>2</xmp:B></dc:creator>', "", f"{DC} {XMP}")),
    "starea": doc(
        desc('<dc:creator><a:w>2</a:w></dc:creator>', "", f'{DC} xmlns:a="http://ns.adobe.com/xmp/sType/Area#"')
    ),
    "starea-undeclared": doc(
        desc('<dc:creator xmlns:a="http://ns.adobe.com/xmp/sType/Area#"><a:w a:k="1">2</a:w></dc:creator>')
    ),
    "parse-type": doc(desc('<dc:creator rdf:parseType="Resource"><dc:x>1</dc:x></dc:creator>')),
    "lang-on-desc": doc(desc(SEQ, 'xml:lang="en"')),
    "plain-attr": doc(desc(SEQ, 'plain="1"')),
    "empty-child": doc(desc('<dc:creator/><dc:rights a=""></dc:rights>')),
    "empty-child-zero": doc(desc('<xmpRights:Owner><rdf:Bag/></xmpRights:Owner>', "", XR)),
    "value-split": doc(desc("<dc:creator>first<b/>second<!-- c -->third</dc:creator>")),
    "value-split-space": doc(desc("<dc:creator>first<!-- c --> </dc:creator>")),
    "cdata": doc(desc("<dc:creator><![CDATA[a <b> & ]] \r\n x]]></dc:creator>")),
    "cdata-end": doc(desc("<dc:creator><![CDATA[a]]]></dc:creator>")),
    "cdata-bad": doc(desc("<dc:creator>a ]]> b</dc:creator>")),
    "cdata-end-quoted": doc(desc("", 'dc:creator="a ]]> b"')),
    "entity-cdata-end": doc(desc("<dc:creator>a ]]&gt; ]&#93;> b</dc:creator>")),
    "entity-numeric": doc(desc("<dc:creator>&#x41;&#66;&#xD83D;&#x1F600;&#38;</dc:creator>")),
    "entity-crlf": doc(desc("<dc:creator>a&#13;\nb</dc:creator>")),
    "entity-big": doc(desc("<dc:creator>&#x110000;</dc:creator>")),
    "entity-zero": doc(desc("<dc:creator>&#0;</dc:creator>")),
    "entity-sign": doc(desc("<dc:creator>&#+65;</dc:creator>")),
    "entity-empty": doc(desc("<dc:creator>&#;</dc:creator>")),
    "entity-unknown": doc(desc("<dc:creator>&copy;</dc:creator>")),
    "entity-bare": doc(desc("<dc:creator>a & b</dc:creator>")),
    "lt-in-attr": doc(desc("", 'dc:creator="<"')),
    "unquoted-attr": doc(desc("", "dc:creator=a")),
    "attr-no-value": doc(desc("", "dc:creator")),
    "mismatch": doc(desc("<dc:creator>x</dc:rights>")),
    "mismatch-prefix": doc(desc('<dc:creator>x</d:creator>', "", f'{DC} xmlns:d="http://purl.org/dc/elements/1.1/"')),
    "truncated": doc(desc(SEQ))[:-20],
    "truncated-tail": doc(desc(SEQ)) + "<broken",
    "junk-before": "junk" + doc(desc(SEQ)),
    "end-first": "</a>" + doc(desc(SEQ)),
    "two-rdf": f'<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF {RDF}/><rdf:RDF {RDF}/></x:xmpmeta>',
    "no-rdf": '<x:xmpmeta xmlns:x="adobe:ns:meta/"></x:xmpmeta>',
    "xapmeta": f'<x:xapmeta xmlns:x="adobe:ns:meta/"><rdf:RDF {RDF}>{desc(SEQ)}</rdf:RDF></x:xapmeta>',
    "empty-rdf": doc(""),
    "bad-rdf-child": doc("<rdf:Other/>" + desc(SEQ)),
    "doctype": '<!DOCTYPE a [<!ENTITY x "y>"> <!-- > --> ]>' + doc(desc(SEQ)),
    "comment-bad": doc(desc(SEQ + "<!-- a -- b -->")),
    "comment-dash": doc(desc(SEQ + "<!-- a --->")),
    "comment-short": doc(desc(SEQ + "<!--> <!---->")),
    "control-char": doc(desc("<dc:creator>a\x01b</dc:creator>")),
    "two-colons": doc(desc("<dc:a:b>x</dc:a:b>")),
    "colon-edge": doc(desc("<dc:creator><dc:>x</dc:><:b/></dc:creator>")),
    "bad-name": doc(desc("<dc:creator><1a/></dc:creator>")),
    "name-chars": doc(desc("<dc:creator><a.b-c_1 é=\"1\" д·=\"2\"/></dc:creator>")),
    "end-space": doc(desc("<dc:creator >x</dc:creator \n>")),
    "end-junk": doc(desc("<dc:creator>x</dc:creator a>")),
    "nbsp": doc(desc("<dc:creator>\u00a0\u2003x\u0085</dc:creator>")),
    "same-local": doc(desc("<dc:creator>1</dc:creator><dc:rights>2</dc:rights><dc:creator>3</dc:creator>")),
    "same-prefix-two-uris": doc(
        desc("<dc:creator>1</dc:creator>") + desc("<dc:rights>2</dc:rights>", "", 'xmlns:dc="urn:dc2"')
    ),
    "cc-attrs-only": doc(desc("", 'cc:license="x"', CC)),
    "cc-empty-attr": doc(desc("", 'cc:license=""', CC)),
    "dc-filtered-cc-kept": doc(desc("<dc:title>a</dc:title>", 'cc:license="x"', f"{DC} {CC}")),
    "pi-inside": doc(desc("<dc:creator>a<?foo bar?></dc:creator>")),
    "self-closing": doc(f'<rdf:Description {DC} dc:creator="a"/>'),
    "empty": "",
    "text-only": "hello",
    # An unpaired surrogate \udcXX is written as the byte XX.
    "invalid-utf8": doc(desc("<dc:creator>a\udcffb</dc:creator>")),
    "invalid-utf8-comment": doc(desc(SEQ + "<!-- \udcff -->")),
    "shared-ns": doc(
        desc("<cc:a>" + "<p:x>1</p:x>" * 50 + "</cc:a>", "", f'{CC} xmlns:p="urn:{"long/" * 200}"')
    ),
    "name-pi-nbsp": doc(desc(SEQ + "<?a\u00a0b c?>")),
    # The last part of the URI becomes a prefix if it is a name.
    "name-uri-letter": doc(desc('<cc:a><a:b xmlns:a="http://e.com/\u00e9" a:x="1"/></cc:a>', "", CC)),
    "name-uri-nbsp": doc(desc('<cc:a><a:b xmlns:a="http://e.com/a\u00a0b" a:x="1"/></cc:a>', "", CC)),
    "name-uri-micro": doc(desc('<cc:a><a:b xmlns:a="http://e.com/\u00b5" a:x="1"/></cc:a>', "", CC)),
}

# Go checks names with the tables `first` and `second` of encoding/xml.
NAMES = {
    "nbsp": "a\u00a0b",
    "combining": "a\u0301b",
    "middle-dot": "a\u00b7b",
    "first-combining": "\u0301a",
    "first-middle-dot": "\u00b7a",
    "first-digit": "\u0661a",
    "digit": "a\u0661",
    # A letter in Unicode, but not in XML 1.0.
    "micro": "\u00b5",
    # On the step of a range and between two steps.
    "step": "\u03da",
    "step-gap": "\u03db",
    "astral": "a\U00020000",
    "first-astral": "\U00020000",
    "replacement": "a\ufffd",
    "invalid-utf8": "a\udcffb",
    "surrogate-utf8": "a\udced\udca0\udc80b",
    "cjk": "\u6771\u4eac",
    "cjk-new": "\u9fa6",
    "cyrillic": "\u0438\u043c\u044f",
}
for case, name in NAMES.items():
    cases[f"name-{case}"] = doc(desc(f"<cc:a><{name}>1</{name}></cc:a>", "", CC))
    cases[f"name-attr-{case}"] = doc(desc(f'<cc:a {name}="1">2</cc:a>', "", CC))
cases["name-prefixed-nbsp"] = doc(desc("<cc:b>1</cc:b><cc:a\u00a0b>2</cc:a\u00a0b>", "", CC))
cases["name-prefixed-attr-nbsp"] = doc(desc("<cc:b>1</cc:b>", 'cc:a\u00a0b="2"', CC))
# The first character of the whole name is `c`.
cases["name-prefixed-middle-dot"] = doc(desc("<cc:\u00b7a>1</cc:\u00b7a>", "", CC))

for name, text in cases.items():
    (out / f"{name}.xmp").write_bytes(text.encode("utf-8", "surrogateescape"))
