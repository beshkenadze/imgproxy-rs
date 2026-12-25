//! Keeps only the copyright-related part of an XMP packet.
//!
//! Go does this with `go-xmp` and registers no metadata models, so only its
//! handling of raw nodes is ported.

mod name_tables;
mod xml;

use std::rc::Rc;

use xml::{Attr, Element, Name, Writer};

const RDF_URI: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";

/// The namespaces that `go-xmp` always knows.
const REGISTRY: [(&str, &str); 4] = [
    ("x", "adobe:ns:meta/"),
    ("xml", XML_URI),
    ("rdf", RDF_URI),
    ("stArea", "http://ns.adobe.com/xmp/sType/Area#"),
];

const PACKET_HEADER: &str = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
    <x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Go XMP SDK 1.0\">";
const PACKET_FOOTER: &str = "</x:xmpmeta>\n<?xpacket end=\"w\"?>";

const KEPT_NAMESPACES: [&str; 3] = ["dc", "xmpRights", "cc"];
const KEPT_DC_NAMES: [&str; 4] = ["rights", "contributor", "creator", "publisher"];

/// Returns `None` when nothing is left or when the packet cannot be parsed.
pub(crate) fn strip_xmp(data: &[u8]) -> Option<Vec<u8>> {
    let mut doc = Document::parse(data)?;

    doc.keep_namespaces(&KEPT_NAMESPACES);

    if let Some(dc) = doc.nodes.iter_mut().find(|n| n.name.local == "dc") {
        dc.children
            .retain(|n| KEPT_DC_NAMES.contains(&strip_prefix(&n.name.local)));
        dc.attrs.retain(|a| {
            a.name
                .local
                .strip_prefix("dc:")
                .is_some_and(|name| KEPT_DC_NAMES.contains(&name))
        });
    }

    if doc.nodes.is_empty() {
        return None;
    }

    Some(doc.into_packet().into_bytes())
}

#[derive(Clone)]
struct Namespace {
    name: Rc<str>,
    uri: Rc<str>,
}

impl Namespace {
    fn registered(find: impl Fn(&str, &str) -> bool) -> Option<Self> {
        REGISTRY
            .iter()
            .find(|(name, uri)| find(name, uri))
            .map(|(name, uri)| Self {
                name: (*name).into(),
                uri: (*uri).into(),
            })
    }
}

#[derive(Default)]
struct Document {
    about: String,
    /// One node per namespace, named after it.
    nodes: Vec<Element>,
    known_namespaces: Vec<Namespace>,
    other_namespaces: Vec<Namespace>,
}

impl Document {
    fn parse(data: &[u8]) -> Option<Self> {
        let mut root = xml::parse(data)?;

        if full_name(&root.name) == "x:xmpmeta" {
            if root.children.len() != 1 {
                return None;
            }
            root = root.children.pop()?;
        }

        if full_name(&root.name) != "rdf:RDF" {
            return None;
        }

        let mut doc = Self::default();

        for description in &root.children {
            for attr in &description.attrs {
                if &*attr.name.space == "xmlns" {
                    doc.add_namespace(&attr.name.local, &attr.value);
                }
            }
        }

        for description in root.children {
            if full_name(&description.name) != "rdf:Description" {
                return None;
            }

            for attr in description.attrs {
                if &*attr.name.space == RDF_URI {
                    if attr.name.local == "about" {
                        doc.about = attr.value;
                    }
                    continue;
                }
                doc.add_attr(attr)?;
            }

            for child in description.children {
                doc.add_child(child)?;
            }
        }

        Some(doc)
    }

    fn add_namespace(&mut self, prefix: &str, uri: &str) {
        let (list, namespace) = match Namespace::registered(|_, u| u == uri) {
            Some(namespace) => (&mut self.known_namespaces, namespace),
            None => (
                &mut self.other_namespaces,
                Namespace {
                    name: prefix.into(),
                    uri: uri.into(),
                },
            ),
        };

        if !list.iter().any(|ns| *ns.uri == *uri) {
            list.push(namespace);
        }
    }

    fn add_attr(&mut self, mut attr: Attr) -> Option<()> {
        self.translate(&mut attr.name);

        if &*attr.name.space == "xmlns"
            || matches!(
                attr.name.local.as_str(),
                "rdf:parseType" | "rdf:type" | "xml:lang"
            )
        {
            return Some(());
        }

        let node = self.node_for(&attr.name)?;
        if attr.value.is_empty() {
            return Some(());
        }

        match node
            .attrs
            .iter_mut()
            .find(|a| a.name.local == attr.name.local)
        {
            Some(existing) => existing.value = attr.value,
            None => node.attrs.push(attr),
        }

        Some(())
    }

    fn add_child(&mut self, mut child: Element) -> Option<()> {
        // Go creates the node of the namespace even if the child is then dropped as empty.
        let name = child.name.clone();
        self.node_for(&name)?;

        self.translate_tree(&mut child);
        if is_zero(&child) {
            return Some(());
        }

        let node = self.node_for(&name)?;
        match node
            .children
            .iter_mut()
            .find(|n| n.name.local == child.name.local)
        {
            Some(existing) => *existing = child,
            None => node.children.push(child),
        }

        Some(())
    }

    fn node_for(&mut self, name: &Name) -> Option<&mut Element> {
        let namespace = self.find_namespace(name)?.name.clone();

        let index = match self.nodes.iter().position(|n| n.name.local == *namespace) {
            Some(index) => index,
            None => {
                self.nodes.push(Element {
                    name: Name::local(&*namespace),
                    ..Default::default()
                });
                self.nodes.len() - 1
            }
        };

        self.nodes.get_mut(index)
    }

    fn namespaces(&self) -> impl Iterator<Item = &Namespace> {
        self.known_namespaces.iter().chain(&self.other_namespaces)
    }

    fn find_namespace(&self, name: &Name) -> Option<&Namespace> {
        self.namespaces()
            .find(|ns| !name.space.is_empty() && ns.uri == name.space)
            .or_else(|| {
                self.namespaces()
                    .find(|ns| &*ns.name == get_prefix(&name.local))
            })
    }

    fn translate(&self, name: &mut Name) {
        if name.space.is_empty() || &*name.space == "xmlns" {
            return;
        }

        let namespace = self
            .find_namespace(name)
            .cloned()
            .or_else(|| Namespace::registered(|_, uri| uri == &*name.space));

        if let Some(namespace) = namespace {
            *name = Name::local(format!("{}:{}", namespace.name, name.local));
        }
    }

    fn translate_tree(&self, element: &mut Element) {
        self.translate(&mut element.name);
        for attr in &mut element.attrs {
            self.translate(&mut attr.name);
        }
        for child in &mut element.children {
            self.translate_tree(child);
        }
    }

    /// Go also forgets the namespaces of the removed nodes, so a kept node
    /// that uses one of them is written without its declaration.
    fn keep_namespaces(&mut self, keep: &[&str]) {
        let (kept, removed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.nodes)
            .into_iter()
            .partition(|n| keep.contains(&n.name.local.as_str()));
        self.nodes = kept;

        for node in removed {
            let uri = self
                .namespaces()
                .find(|ns| *ns.name == *node.name.local)
                .map(|ns| ns.uri.clone());

            if let Some(uri) = uri {
                self.known_namespaces.retain(|ns| ns.uri != uri);
                self.other_namespaces.retain(|ns| ns.uri != uri);
            }
        }
    }

    /// The namespaces to declare for a node. Go collects them in a random order.
    fn used_namespaces(&self, element: &Element, used: &mut Vec<Namespace>) {
        for child in &element.children {
            self.used_namespaces(child, used);
        }

        let own = if element.name.space.is_empty() {
            get_prefix(&element.name.local)
        } else {
            &element.name.space
        };

        for name in std::iter::once(own).chain(
            element
                .attrs
                .iter()
                .map(|attr| get_prefix(&attr.name.local)),
        ) {
            let namespace = self
                .namespaces()
                .find(|ns| &*ns.name == name)
                .cloned()
                .or_else(|| Namespace::registered(|n, _| n == name));

            if let Some(namespace) = namespace
                && &*namespace.uri != RDF_URI
                && &*namespace.uri != XML_URI
                && !used.iter().any(|ns| ns.uri == namespace.uri)
            {
                used.push(namespace);
            }
        }
    }

    fn into_packet(mut self) -> String {
        let mut rdf = Element {
            name: Name::local("rdf:RDF"),
            attrs: vec![namespace_attr("rdf", RDF_URI)],
            ..Default::default()
        };

        for mut node in std::mem::take(&mut self.nodes) {
            let mut used = Vec::new();
            self.used_namespaces(&node, &mut used);

            let mut attrs: Vec<_> = used
                .iter()
                .map(|ns| namespace_attr(&ns.name, &ns.uri))
                .collect();
            attrs.push(Attr {
                name: Name::local("rdf:about"),
                value: self.about.clone(),
            });
            attrs.append(&mut node.attrs);

            if attrs.len() <= 2 && node.children.is_empty() {
                continue;
            }

            rdf.children.push(Element {
                name: Name::local("rdf:Description"),
                attrs,
                value: String::new(),
                children: node.children,
            });
        }

        let mut writer = Writer::default();
        writer.element(&rdf);

        format!("{PACKET_HEADER}{}{PACKET_FOOTER}", writer.out)
    }
}

fn namespace_attr(prefix: &str, uri: &str) -> Attr {
    Attr {
        name: Name::local(format!("xmlns:{prefix}")),
        value: uri.to_owned(),
    }
}

/// The name with the standard prefix of its namespace, if it is a registered one.
fn full_name(name: &Name) -> String {
    match REGISTRY.iter().find(|(_, uri)| *uri == &*name.space) {
        Some((prefix, _)) => format!("{prefix}:{}", name.local),
        None => name.local.clone(),
    }
}

fn is_zero(element: &Element) -> bool {
    element.value.is_empty()
        && element.attrs.iter().all(|attr| attr.value.is_empty())
        && element.children.iter().all(is_zero)
}

fn get_prefix(name: &str) -> &str {
    name.split_once(':').map_or(name, |(prefix, _)| prefix)
}

fn strip_prefix(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, local)| local)
}

#[cfg(test)]
mod tests {
    use super::strip_xmp;

    /// Go writes the namespace declarations of a description in a random order.
    fn sort_declarations(packet: &str) -> String {
        packet
            .split_inclusive('>')
            .map(|tag| {
                let Some(start) = tag.find("<rdf:Description xmlns:") else {
                    return tag.to_owned();
                };
                let attrs_start = start + "<rdf:Description ".len();
                let Some(len) = tag[attrs_start..].find("rdf:about=") else {
                    return tag.to_owned();
                };
                let mut declarations: Vec<_> = tag[attrs_start..attrs_start + len]
                    .split_inclusive(' ')
                    .collect();
                declarations.sort_unstable();
                format!(
                    "{}{}{}",
                    &tag[..attrs_start],
                    declarations.concat(),
                    &tag[attrs_start + len..]
                )
            })
            .collect()
    }

    /// `testdata/xmp/<name>.stripped` is what Go `stripXMP` returned for
    /// `<name>.xmp`; it is empty where Go returned `nil`.
    #[test]
    fn matches_go() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/xmp");
        let mut count = 0;
        let mut failed = Vec::new();

        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "xmp") {
                continue;
            }
            count += 1;

            let want = std::fs::read_to_string(path.with_extension("stripped")).unwrap();
            let got = strip_xmp(&std::fs::read(&path).unwrap()).unwrap_or_default();
            let got = String::from_utf8(got).unwrap();

            if sort_declarations(&got) != sort_declarations(&want) {
                failed.push(format!("{}\n  got: {got}\n want: {want}", path.display()));
            }
        }

        assert!(count > 0);
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// Run with `/usr/bin/time -l` to measure the memory.
    #[test]
    #[ignore = "a manual check of memory and time"]
    fn large_shared_namespace() {
        let packet = rdf_packet(&format!(
            r#"<rdf:Description xmlns:cc="http://creativecommons.org/ns#" xmlns:p="{}"><cc:a>{}<p:y>1</p:y></cc:a></rdf:Description>"#,
            "u".repeat(64 * 1024),
            "<p:x/>".repeat(100_000),
        ));

        assert!(strip_xmp(packet.as_bytes()).is_some());
    }

    /// `N` namespaces on one element and `N` properties. The time grows with
    /// the square of `N` here and in go-xmp: for N = 16000 (a 1 MB packet)
    /// Go needs 2.5 s and this code 1.4 s on the same machine. The same holds
    /// for one prefix used `N` times behind `N` later declarations (0.5 MB):
    /// Go 1.2 s, this code 0.3 s.
    fn many_namespaces_packet(n: usize) -> String {
        let declarations: String = (0..n)
            .map(|i| format!(r#" xmlns:p{i}="http://example.com/{i}/""#))
            .collect();
        let properties: String = (0..n).map(|i| format!("<p{i}:x>v</p{i}:x>")).collect();

        rdf_packet(&format!(
            r#"<rdf:Description xmlns:cc="http://creativecommons.org/ns#"{declarations}><cc:license>l</cc:license>{properties}</rdf:Description>"#
        ))
    }

    #[test]
    #[ignore = "a manual check of time: N=16000 cargo test ... -- --ignored"]
    fn many_namespaces_time() {
        let n = std::env::var("N").map_or(16_000, |n| n.parse().unwrap());
        // PACKET_IN times a packet of another shape, made outside.
        let packet = match std::env::var("PACKET_IN") {
            Ok(path) => std::fs::read_to_string(path).unwrap(),
            Err(_) => many_namespaces_packet(n),
        };
        if let Ok(path) = std::env::var("PACKET_OUT") {
            std::fs::write(path, &packet).unwrap();
        }

        let start = std::time::Instant::now();
        let stripped = strip_xmp(packet.as_bytes());
        println!(
            "N {n}: {} bytes in, {:?} bytes out, {:?}",
            packet.len(),
            stripped.map(|s| s.len()),
            start.elapsed()
        );
    }

    fn rdf_packet(body: &str) -> String {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{body}</rdf:RDF></x:xmpmeta>"#
        )
    }

    #[test]
    fn deep_nesting_is_dropped() {
        // x:xmpmeta, rdf:RDF and rdf:Description are levels too.
        let max = super::xml::MAX_DEPTH - 3;
        let strip_nested = |depth: usize| {
            strip_xmp(
                rdf_packet(&format!(
                    r#"<rdf:Description xmlns:cc="http://creativecommons.org/ns#">{}deep{}</rdf:Description>"#,
                    "<cc:a>".repeat(depth),
                    "</cc:a>".repeat(depth),
                ))
                .as_bytes(),
            )
        };

        let kept = String::from_utf8(strip_nested(max).unwrap()).unwrap();
        assert!(kept.contains("<cc:a>deep</cc:a>"));
        assert_eq!(kept.matches("<cc:a>").count(), max);

        assert_eq!(strip_nested(max + 1), None);
    }
}
