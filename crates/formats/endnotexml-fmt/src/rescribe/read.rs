//! EndNote XML → rescribe IR. See the parent module for the IR's shape.

use super::text::{inlines, is_multiline, normalized};
use super::types::Item;
use super::*;
use crate::ast::is_container;
use crate::emit::emit_fragment;
use crate::parse::parse_str;
use crate::{Diagnostic, Element, EndNoteDoc, LeafKind, Record, XmlNode};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Properties,
    Severity, WarningKind,
};
use rescribe_std::{PropValue, node, prop};
use std::collections::{HashMap, HashSet};

/// Parse EndNote XML into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse EndNote XML with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    Ok(convert(parse_str(input)))
}

/// Parse an EndNote XML file, whose XML declaration can name an encoding other
/// than UTF-8.
pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
    Ok(convert(crate::parse::parse(input)))
}

fn convert((doc, diagnostics): (EndNoteDoc, Vec<Diagnostic>)) -> ConversionResult<Document> {
    let mut warnings: Vec<FidelityWarning> = diagnostics
        .into_iter()
        .map(|d| {
            let message = format!("{} at bytes {}..{}", d.message, d.span.start, d.span.end);
            lost(Severity::Major, "endnotexml-syntax", message)
        })
        .collect();
    if doc.xml_decl.is_some_and(|decl| decl.standalone.is_some()) {
        let message = "`standalone` in the XML declaration dropped";
        warnings.push(lost(Severity::Minor, "endnotexml-standalone", message));
    }

    let mut content = convert_top_level(&doc.nodes, &mut warnings);
    let is_entry = |n: &Node| n.kind.as_str() == node::BIBLIOGRAPHY_ENTRY;
    if content.iter().any(is_entry) {
        make_keys_unique(&mut content);
        content = vec![Node::new(node::BIBLIOGRAPHY).children(content)];
    }
    let document = Document {
        content: Node::new(node::DOCUMENT).children(content),
        resources: Default::default(),
        metadata: Properties::new(),
        source: None,
    };
    ConversionResult::with_warnings(document, warnings)
}

fn lost(severity: Severity, feature: &str, message: impl Into<String>) -> FidelityWarning {
    FidelityWarning::new(
        severity,
        WarningKind::FeatureLost(feature.to_string()),
        message,
    )
}

/// Records, whatever they are wrapped in, and everything beside them.
fn convert_top_level(nodes: &[XmlNode], warnings: &mut Vec<FidelityWarning>) -> Vec<Node> {
    let wrappers = wrappers(nodes);
    let mut out = Vec::new();
    let mut stack = vec![nodes.iter()];
    while let Some(siblings) = stack.last_mut() {
        let Some(xml) = siblings.next() else {
            stack.pop();
            continue;
        };
        match xml {
            XmlNode::Element(e) if e.name == "record" => out.push(convert_record(e)),
            XmlNode::Element(e)
                if matches!(e.name.as_str(), "xml" | "records")
                    || wrappers.contains(&std::ptr::from_ref(e)) =>
            {
                if !matches!(e.name.as_str(), "xml" | "records") {
                    let message = format!("<{}> around records dropped", e.name);
                    warnings.push(lost(Severity::Minor, "endnotexml-wrapper", message));
                } else if !e.attrs.is_empty() {
                    let message = format!("attributes of <{}> dropped", e.name);
                    warnings.push(lost(Severity::Minor, "endnotexml-attribute", message));
                }
                stack.push(e.children.iter());
            }
            _ => out.push(
                Node::new(node::RAW_BLOCK)
                    .prop(prop::FORMAT, FORMAT)
                    .prop(prop::CONTENT, emit_fragment(std::slice::from_ref(xml))),
            ),
        }
    }
    out
}

/// The elements that have a record somewhere inside.
fn wrappers(nodes: &[XmlNode]) -> HashSet<*const Element> {
    let mut found = HashSet::new();
    let mut open: Vec<&Element> = Vec::new();
    let mut stack = vec![nodes.iter()];
    while let Some(siblings) = stack.last_mut() {
        match siblings.next() {
            Some(XmlNode::Element(e)) if e.name == "record" => {
                for wrapper in open.iter().rev() {
                    if !found.insert(std::ptr::from_ref(*wrapper)) {
                        break;
                    }
                }
            }
            Some(XmlNode::Element(e)) => {
                open.push(e);
                stack.push(e.children.iter());
            }
            Some(XmlNode::Leaf(_)) => {}
            None => {
                open.pop();
                stack.pop();
            }
        }
    }
    found
}

/// Whether the entry's key is made up.
pub(super) fn has_generated_key(entry: &Node) -> bool {
    !entry.props.contains(LABEL) && !entry.props.contains(REC_NUMBER)
}

/// Add `a`, `b` and so on to made-up keys that occur more than once.
fn make_keys_unique(entries: &mut [Node]) {
    let key = |entry: &Node| entry.props.get_str(KEY).map(str::to_string);
    let mut used: HashSet<String> = entries
        .iter()
        .filter(|entry| !has_generated_key(entry))
        .filter_map(key)
        .collect();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    for entry in entries {
        let Some(base) = key(entry).filter(|_| has_generated_key(entry)) else {
            continue;
        };
        let suffix = next_suffix.entry(base.clone()).or_default();
        let mut unique = base.clone();
        while !used.insert(unique.clone()) {
            unique = match u8::try_from(*suffix) {
                Ok(n) if n < 26 => format!("{base}{}", char::from(b'a' + n)),
                _ => format!("{base}-{suffix}"),
            };
            *suffix += 1;
        }
        entry.props.set(KEY, unique);
    }
}

/// Also tells the writer whether an entry has changed since it was read, so
/// the result may depend on nothing but the record.
pub(super) fn convert_record(element: &Element) -> Node {
    let record = Record(element);
    let value = |path| record.text(path).map(|text| normalized(&text));
    let non_empty = |path| value(path).filter(|text| !text.is_empty());
    let mut entry = Node::new(node::BIBLIOGRAPHY_ENTRY)
        .prop(RAW, emit_fragment(&[element.clone().into()]))
        .prop(REF_TYPE, value("ref-type").unwrap_or_default());
    if let Some(name) = record.ref_type_name() {
        entry = entry.prop(REF_TYPE_NAME, name);
    }
    let label = non_empty("label");
    let rec_number = non_empty("rec-number");
    let key = label.clone().or_else(|| rec_number.clone());
    entry = entry.prop(KEY, key.unwrap_or_else(|| generate_key(record)));
    if let Some(label) = label {
        entry = entry.prop(LABEL, label);
    }
    if let Some(rec_number) = rec_number {
        entry = entry.prop(REC_NUMBER, rec_number);
    }
    let year = value("dates/year").and_then(|year| year.parse::<i64>().ok());
    if let Some(year) = year {
        let date = HashMap::from([("year".to_string(), PropValue::Int(year))]);
        entry = entry.prop(prop::DATE, PropValue::Map(date));
    }

    let mut reader = FieldReader {
        record,
        item: Item::of(record),
        // What became a property of the entry, only the first time it occurs.
        taken: vec!["ref-type", "rec-number", "label"],
        fields: Vec::new(),
    };
    if year.is_some() {
        reader.taken.push("dates/year");
    }
    reader.container(element, "", 0);
    entry.children(reader.fields)
}

struct FieldReader<'a> {
    record: Record<'a>,
    item: Item,
    taken: Vec<&'static str>,
    fields: Vec<Node>,
}

impl FieldReader<'_> {
    fn container(&mut self, container: &Element, path: &str, depth: usize) {
        /// As in `urls/web-urls/url`. Anything deeper isn't EndNote's.
        const MAX_DEPTH: usize = 3;
        for child in &container.children {
            let element = match child {
                XmlNode::Element(element) => element,
                XmlNode::Leaf(leaf) => {
                    let is_text = matches!(
                        leaf.kind,
                        LeafKind::Text | LeafKind::CData | LeafKind::EntityRef
                    );
                    if is_text {
                        let mut holder = Element::new("");
                        holder.children.push(child.clone());
                        let path = if path.is_empty() { RECORD_PATH } else { path };
                        let content = inlines(&holder, false);
                        if !content.is_empty() {
                            self.fields.push(field("misc", path, content));
                        }
                    }
                    continue;
                }
            };
            let path = match path {
                "" | "contributors" => element.name.clone(),
                _ => format!("{path}/{}", element.name),
            };
            if let Some(i) = self.taken.iter().position(|&t| t == path) {
                self.taken.swap_remove(i);
            } else if is_container(&element.name) && depth < MAX_DEPTH {
                self.container(element, &path, depth + 1);
            } else {
                self.field(element, &path);
            }
        }
    }

    fn field(&mut self, element: &Element, path: &str) {
        let text = || normalized(&element.text());
        let scheme = match path {
            "isbn" => Some(self.item.isbn_scheme()),
            "issn" => Some("issn"),
            "electronic-resource-num" => Some("doi"),
            _ if element.name == "url" => Some("url"),
            _ => None,
        };
        if let Some(scheme) = scheme {
            let field = field("identifier", path, text_node(text()));
            self.fields.push(field.prop(prop::FIELD_SCHEME, scheme));
            return;
        }
        let mut role = self.item.role(path);
        if role == "page_first" {
            if let Some((first, last)) = split_pages(&text()) {
                self.fields.push(field(role, path, text_node(first)));
                self.fields
                    .extend(last.map(|last| field("page_last", path, text_node(last))));
                return;
            }
            role = "misc";
        }
        // Some programs give a journal's name only here.
        if path == "periodical/full-title"
            && self.item.is_periodical()
            && self.record.secondary_title().is_none()
        {
            role = "container_title";
        }
        let mut node = field(role, path, inlines(element, is_multiline(path)));
        if path == "foreign-keys/key" {
            for (name, key) in KEY_ATTRS {
                if let Some(value) = element.attr(name) {
                    node = node.prop(key, value);
                }
            }
        }
        self.fields.push(node);
    }
}

fn field(role: &str, path: &str, content: Vec<Node>) -> Node {
    Node::new(node::BIBLIOGRAPHY_FIELD)
        .prop(prop::FIELD_ROLE, role)
        .prop(FIELD, path)
        .children(content)
}

fn text_node(text: String) -> Vec<Node> {
    if text.is_empty() {
        return Vec::new();
    }
    vec![Node::new(node::TEXT).prop(prop::CONTENT, text)]
}

/// `None` unless this is a page number or a range of two. Anything else,
/// such as `S12` or `1-5, 9`, isn't taken apart.
fn split_pages(text: &str) -> Option<(String, Option<String>)> {
    let number = |s: &str| {
        let s = s.trim();
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.to_string())
    };
    if let Some(page) = number(text) {
        return Some((page, None));
    }
    ["--", "\u{2013}", "\u{2014}", "-"].iter().find_map(|sep| {
        let (first, last) = text.split_once(sep)?;
        Some((number(first)?, Some(number(last)?)))
    })
}

/// The first author's family name and the year.
fn generate_key(record: Record<'_>) -> String {
    let author = record.text("contributors/authors/author");
    let name = match &author {
        Some(author) => author
            .split(',')
            .next()
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(8)
            .collect::<String>()
            .to_lowercase(),
        None => "unknown".to_string(),
    };
    name + record.year().unwrap_or_default().trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(record: &str) -> Node {
        let xml = format!("<xml><records><record>{record}</record></records></xml>");
        let result = parse(&xml).unwrap();
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        result.value.content.children[0].children[0].clone()
    }

    fn text(node: &Node) -> Option<&str> {
        node.props.get_str(prop::CONTENT)
    }

    #[test]
    fn styles_become_inline_nodes() {
        let entry = entry(
            "<titles><title>\n <style face=\"normal\" font=\"default\" size=\"100%\">A </style>\
             <style face=\"bold italic\" font=\"Symbol\" charset=\"2\">B</style>\n</title></titles>",
        );
        let [plain, strong] = entry.children[0].children.as_slice() else {
            panic!("{entry:?}");
        };
        assert_eq!(text(plain), Some("A "));
        assert_eq!(strong.kind.as_str(), node::STRONG);
        assert_eq!(strong.children[0].kind.as_str(), node::EMPHASIS);
        let span = &strong.children[0].children[0];
        assert_eq!(span.props.get_str(prop::STYLE_FONT), Some("Symbol"));
        assert_eq!(span.props.get_str("endnote:charset"), Some("2"));
        assert_eq!(text(&span.children[0]), Some("B"));
    }

    #[test]
    fn white_space_around_values_is_layout() {
        let entry = entry(
            "<rec-number> 7\n</rec-number><titles><title>\n A\n  title </title></titles>\
             <abstract>\n One&#xD;Two\n</abstract>",
        );
        assert_eq!(entry.props.get_str(KEY), Some("7"));
        assert_eq!(text(&entry.children[0].children[0]), Some("A title"));
        let kinds: Vec<_> = entry.children[1]
            .children
            .iter()
            .map(|n| n.kind.as_str())
            .collect();
        assert_eq!(kinds, [node::TEXT, node::LINE_BREAK, node::TEXT]);
    }

    #[test]
    fn fields_keep_their_order() {
        let entry = entry(
            "<custom1>c</custom1><dates><year>2020</year><year>2021</year></dates>\
             <contributors><translated-authors><author>T</author></translated-authors>\
             </contributors><pages>5-9</pages><keywords>a; b</keywords>stray",
        );
        let paths: Vec<_> = entry
            .children
            .iter()
            .filter_map(|f| f.props.get_str(FIELD))
            .collect();
        assert_eq!(
            paths,
            [
                "custom1",
                "dates/year",
                "translated-authors/author",
                "pages",
                "pages",
                "keywords",
                "."
            ]
        );
        assert_eq!(entry.props.get_str(KEY), Some("unknown2020"));
    }

    #[test]
    fn isbn_depends_on_the_type() {
        for (ref_type, scheme) in [
            ("17", "issn"),
            ("6", "isbn"),
            ("27", "report-number"),
            ("25", "patent-number"),
        ] {
            let entry = entry(&format!("<ref-type>{ref_type}</ref-type><isbn>1</isbn>"));
            let field = &entry.children[0];
            assert_eq!(field.props.get_str(prop::FIELD_SCHEME), Some(scheme));
        }
    }

    #[test]
    fn records_are_found_in_any_wrapper() {
        let result = parse(
            "<EndNote><Cite><Author>A</Author><record><rec-number>1</rec-number></record></Cite>\
             </EndNote>",
        )
        .unwrap();
        assert_eq!(result.warnings.len(), 2);
        let kinds: Vec<_> = result.value.content.children[0]
            .children
            .iter()
            .map(|n| n.kind.as_str())
            .collect();
        assert_eq!(kinds, [node::RAW_BLOCK, node::BIBLIOGRAPHY_ENTRY]);
    }

    #[test]
    fn made_up_keys_are_unique() {
        let record = "<record><dates><year>2020</year></dates></record>";
        let xml = format!("<xml><records>{}</records></xml>", record.repeat(3));
        let doc = parse(&xml).unwrap().value;
        let keys: Vec<_> = doc.content.children[0]
            .children
            .iter()
            .filter_map(|entry| entry.props.get_str(KEY))
            .collect();
        assert_eq!(keys, ["unknown2020", "unknown2020a", "unknown2020b"]);
    }
}
