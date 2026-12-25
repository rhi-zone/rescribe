//! rescribe IR → EndNote XML. See the parent module for the IR's shape.

use super::foreign::{Target, person_name, target};
use super::read::{convert_record, has_generated_key};
use super::text::{is_multiline, plain_text, xml};
use super::types::{Item, ref_type_for};
use super::*;
use crate::ast::is_container;
use crate::emit::emit as emit_xml;
use crate::parse::parse_fragment;
use crate::{Element, EndNoteDoc, LeafKind, XmlNode};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Properties with the key of an entry, by precedence.
const KEY_PROPS: [&str; 4] = ["bibtex:key", "csl:id", "ris:key", prop::ID];
/// Properties with the type of an entry.
const TYPE_PROPS: [&str; 4] = [
    "bibtex:entry-type",
    "csl:type",
    "ris:type",
    "jats:attr:publication-type",
];

/// Emit a document as EndNote XML.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as EndNote XML with options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = RecordWriter::default();
    for (key, _) in doc.metadata.iter() {
        writer.lost_property(node::DOCUMENT, key);
    }
    writer.collect(&doc.content);
    let mut xml = EndNoteDoc::new([]);
    if let Some(XmlNode::Element(root)) = xml.nodes.first_mut()
        && let Some(XmlNode::Element(records)) = root.children.first_mut()
    {
        records.children = writer.records;
    }
    xml.nodes.splice(0..0, writer.doctypes);
    let warnings = writer.warnings.into_values().collect();
    Ok(ConversionResult::with_warnings(emit_xml(&xml), warnings))
}

#[derive(Default)]
struct RecordWriter {
    records: Vec<XmlNode>,
    /// These can't be inside an element.
    doctypes: Vec<XmlNode>,
    /// Record numbers that are taken.
    numbers: HashSet<String>,
    last_number: usize,
    /// By message, so that each is given once and their order is fixed.
    warnings: std::collections::BTreeMap<String, FidelityWarning>,
}

impl RecordWriter {
    fn warn(&mut self, severity: Severity, kind: WarningKind, message: String) {
        let warning = FidelityWarning::new(severity, kind, message.clone());
        self.warnings.entry(message).or_insert(warning);
    }

    fn simplified(&mut self, name: &str, message: String) {
        self.warn(
            Severity::Minor,
            WarningKind::Simplified(name.to_string()),
            message,
        );
    }

    fn lost_property(&mut self, kind: &str, key: &str) {
        let message = format!("EndNote XML has no `{key}` on `{kind}`");
        let kind = WarningKind::UnsupportedProperty(key.to_string());
        self.warn(Severity::Minor, kind, message);
    }

    fn unsupported(&mut self, kind: &str) {
        let message = format!("EndNote XML only holds references; `{kind}` content dropped");
        let kind = WarningKind::UnsupportedNode(kind.to_string());
        self.warn(Severity::Major, kind, message);
    }

    fn collect(&mut self, root: &Node) {
        let mut entries = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node.kind.as_str() {
                node::BIBLIOGRAPHY_ENTRY => entries.push(node),
                node::RAW_BLOCK if node.props.get_str(prop::FORMAT) == Some(FORMAT) => {
                    entries.push(node);
                }
                kind => {
                    // Containers without content of their own lose nothing.
                    if node.children.is_empty() && !node.props.is_empty() {
                        self.unsupported(kind);
                    }
                    stack.extend(node.children.iter().rev());
                }
            }
        }
        self.numbers = entries
            .iter()
            .filter_map(|entry| entry.props.get_str(REC_NUMBER))
            .map(str::to_string)
            .collect();
        for node in entries {
            if node.kind.as_str() == node::BIBLIOGRAPHY_ENTRY {
                let record = match unchanged_record(node) {
                    Some(record) => record,
                    None => self.record(node).into(),
                };
                self.records.push(record);
                continue;
            }
            let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
            for xml in parse_fragment(content) {
                match &xml {
                    XmlNode::Leaf(leaf) if leaf.kind == LeafKind::Doctype => {
                        self.doctypes.push(xml);
                    }
                    _ => self.records.push(xml),
                }
            }
        }
    }

    /// Build a record from an entry's properties and fields.
    fn record(&mut self, entry: &Node) -> Element {
        if entry.props.contains(RAW) {
            let key = entry.props.get_str(KEY).unwrap_or_default();
            let message = format!(
                "`{key}` was edited: attributes, comments and unknown markup of its source record \
                 are lost"
            );
            let kind = WarningKind::FeatureLost("endnotexml-source".to_string());
            self.warn(Severity::Minor, kind, message);
        }
        // Nested entries (an article within its journal, say) share one record,
        // and so do nested fields.
        let mut parts = Vec::new();
        let mut stack = vec![entry];
        while let Some(node) = stack.pop() {
            let is_nested = |n: &Node| {
                matches!(
                    n.kind.as_str(),
                    node::BIBLIOGRAPHY_ENTRY | node::BIBLIOGRAPHY_FIELD
                )
            };
            let is_entry = node.kind.as_str() == node::BIBLIOGRAPHY_ENTRY;
            let is_group = is_nested(node) && node.children.iter().any(is_nested);
            if is_entry || is_group {
                stack.extend(node.children.iter().rev());
            }
            if is_entry || !is_group {
                parts.push(node);
            }
        }

        let mut record = Element::new("record");
        let number = match entry.props.get_str(REC_NUMBER) {
            Some(number) => number.to_string(),
            None => self.new_number(),
        };
        add(&mut record, "rec-number", vec![XmlNode::text(number)]);
        if let Some(label) = label(entry) {
            add(&mut record, "label", vec![XmlNode::text(label)]);
        }
        let (ref_type, item) = self.ref_type(entry);
        record.children.push(ref_type.into());

        let mut has_date = false;
        let mut parts = parts.into_iter().peekable();
        while let Some(part) = parts.next() {
            match part.kind.as_str() {
                node::BIBLIOGRAPHY_ENTRY => {
                    self.entry_props(&mut record, part, &mut has_date);
                }
                node::BIBLIOGRAPHY_FIELD => {
                    let last = match role(part) {
                        "page_first" => parts.next_if(|next| role(next) == "page_last"),
                        _ => None,
                    };
                    self.field(&mut record, part, last, item);
                }
                kind => {
                    let text = plain_text(part);
                    // Citations that are written out have punctuation between
                    // their fields.
                    if text.contains(char::is_alphanumeric) {
                        let message =
                            format!("`{kind}` between the fields of an entry added to the notes");
                        self.simplified(kind, message);
                        add_note(&mut record, vec![XmlNode::text(text.trim())]);
                    }
                }
            }
        }
        sort_children(&mut record);
        record
    }

    fn new_number(&mut self) -> String {
        loop {
            self.last_number += 1;
            let number = self.last_number.to_string();
            if !self.numbers.contains(&number) {
                return number;
            }
        }
    }

    fn ref_type(&mut self, entry: &Node) -> (Element, Item) {
        let props = &entry.props;
        let (number, name, item) = if let Some(number) = props.get_str(REF_TYPE) {
            let name = props.get_str(REF_TYPE_NAME);
            (number, name, Item::from_ref_type(name, number))
        } else {
            let foreign = TYPE_PROPS.iter().find_map(|key| props.get_str(key));
            let known = foreign.map_or_else(|| ref_type_for("misc"), ref_type_for);
            if let (Some(foreign), None) = (foreign, known) {
                let message =
                    format!("EndNote has no reference type for `{foreign}`; written as Generic");
                self.simplified(foreign, message);
            }
            let (number, name, item) = known.unwrap_or(("13", "Generic", Item::Document));
            (number, Some(name), item)
        };
        let mut element = Element::new("ref-type");
        if let Some(name) = name {
            element = element.with_attr("name", name);
        }
        (element.with_text(number), item)
    }

    /// The date, and warnings for all properties that a record doesn't have.
    fn entry_props(&mut self, record: &mut Element, entry: &Node, has_date: &mut bool) {
        for (key, value) in entry.props.iter() {
            let is_date_text = matches!(
                key.as_str(),
                "ris:date" | "ris:full-date" | "bibtex:raw-date" | "tei:date-text"
            );
            let known = match (key.as_str(), value) {
                (prop::DATE, PropValue::Map(date)) if !*has_date => {
                    *has_date = self.date(record, date);
                    true
                }
                // The date's source. What isn't a number has no other place.
                (_, PropValue::String(text)) if is_date_text => !text.contains(char::is_alphabetic),
                (key, _) => {
                    KEY_PROPS.contains(&key)
                        || TYPE_PROPS.contains(&key)
                        || [RAW, REF_TYPE, REF_TYPE_NAME, REC_NUMBER, LABEL, KEY].contains(&key)
                        || matches!(key, "docbook:tag" | "jats:tag" | "tei:tag")
                        || matches!(key, "ris:date-tag" | "ris:date-index")
                        || matches!(
                            key,
                            "ris:full-date-index" | "jats:date-at" | "tei:date-attr"
                        )
                }
            };
            if !known {
                self.lost_property(node::BIBLIOGRAPHY_ENTRY, key);
            }
        }
    }

    /// Whether there was a date to write.
    fn date(&mut self, record: &mut Element, date: &HashMap<String, PropValue>) -> bool {
        let part = |name: &str| match date.get(name) {
            Some(PropValue::Int(n)) => Some(*n),
            _ => None,
        };
        let (year, month) = (part("year"), part("month"));
        let day = month.and(part("day"));
        for key in date.keys() {
            let written = match key.as_str() {
                "year" => year.is_some(),
                "month" => year.and(month).is_some(),
                "day" => year.and(day).is_some(),
                _ => false,
            };
            if !written {
                self.lost_property(node::BIBLIOGRAPHY_ENTRY, &format!("{}/{key}", prop::DATE));
            }
        }
        let Some(year) = year else {
            return false;
        };
        add(record, "dates/year", vec![XmlNode::text(year.to_string())]);
        if let Some(month) = month {
            let day = day.map(|day| format!("-{day:02}")).unwrap_or_default();
            let text = format!("{year:04}-{month:02}{day}");
            add(record, "dates/pub-dates/date", vec![XmlNode::text(text)]);
        }
        true
    }

    /// `last` is the last page, if `field` is the first one.
    fn field(&mut self, record: &mut Element, field: &Node, last: Option<&Node>, item: Item) {
        let path = match field.props.get_str(FIELD) {
            Some(path) => path,
            None => match target(field, item) {
                Target::Path(path) => path,
                Target::Misread(path) => {
                    let name = field.props.get_str(prop::FIELD_SCHEME);
                    let name = name.unwrap_or(role(field));
                    let message = format!(
                        "in a reference of this type, `{path}` isn't the `{name}` it was written for"
                    );
                    self.simplified(name, message);
                    path
                }
                Target::Note(name) => {
                    let message =
                        format!("EndNote XML has no field for `{name}`; added to the notes");
                    self.simplified(&name, message);
                    let text = format!("{name}: {}", plain_text(field));
                    add_note(record, vec![XmlNode::text(text)]);
                    return;
                }
            },
        };
        let is_foreign = !field.props.contains(FIELD);
        let is_person = path.ends_with("authors/author");
        let name = person_name(field).filter(|_| is_person && is_foreign);
        let mut content = match name {
            Some(name) => vec![XmlNode::text(name)],
            None => {
                let mut lost = BTreeSet::new();
                let content = xml(&field.children, is_multiline(path), &mut lost);
                for kind in lost {
                    let message =
                        format!("EndNote XML has no `{kind}` in a field; its text was kept");
                    self.simplified(&kind, message);
                }
                content
            }
        };
        if let Some(last) = last {
            content.push(XmlNode::text(format!("-{}", plain_text(last))));
        }
        if path == "notes" {
            add_note(record, content);
            return;
        }
        let element = if is_person {
            add(record, &format!("contributors/{path}"), content)
        } else {
            add(record, path, content)
        };
        for (name, key) in KEY_ATTRS {
            if let Some(value) = field.props.get_str(key) {
                element
                    .attrs
                    .push((name.to_string(), value.to_string().into()));
            }
        }
    }
}

/// The record an entry was read from, if the entry still says the same.
fn unchanged_record(entry: &Node) -> Option<XmlNode> {
    let nodes = parse_fragment(entry.props.get_str(RAW)?);
    let record = nodes.first()?.as_element()?;
    let mut read = convert_record(record);
    if is_made_up(entry, &read)
        && let Some(key) = entry.props.get_str(KEY)
    {
        read.props.set(KEY, key);
    }
    (read == *entry).then(|| record.clone().into())
}

/// Whether the reader made up the key of an entry, up to a suffix. `source` is
/// what the entry's record says.
fn is_made_up(entry: &Node, source: &Node) -> bool {
    let key = |entry: &Node| entry.props.get_str(KEY).map(str::to_string);
    let base = key(source).filter(|_| has_generated_key(source));
    base.is_some_and(|base| key(entry).is_some_and(|key| key.starts_with(&base)))
}

fn label(entry: &Node) -> Option<&str> {
    let props = &entry.props;
    let label = props.get_str(LABEL);
    let source = props.get_str(RAW).map(parse_fragment).unwrap_or_default();
    let source = source.first().and_then(XmlNode::as_element);
    // The key follows from the rest unless it was edited.
    let key = props.get_str(KEY).filter(|&key| {
        Some(key) != label
            && Some(key) != props.get_str(REC_NUMBER)
            && source.is_none_or(|record| !is_made_up(entry, &convert_record(record)))
    });
    key.or(label)
        .or_else(|| KEY_PROPS.iter().find_map(|key| props.get_str(key)))
}

fn role(field: &Node) -> &str {
    field.props.get_str(prop::FIELD_ROLE).unwrap_or("misc")
}

/// Append an element at a path below `record`, reusing the containers that
/// are already there. Content for a container is added to it.
fn add<'a>(record: &'a mut Element, path: &str, content: Vec<XmlNode>) -> &'a mut Element {
    let mut parent = record;
    let mut names = path
        .split('/')
        .filter(|name| *name != RECORD_PATH)
        .peekable();
    while let Some(name) = names.next() {
        let found = parent
            .children
            .iter()
            .position(|c| c.as_element().is_some_and(|e| e.name == name))
            .filter(|_| names.peek().is_some() || is_container(name));
        let index = found.unwrap_or_else(|| {
            parent.children.push(Element::new(name).into());
            parent.children.len() - 1
        });
        parent = child_mut(parent, index);
    }
    parent.children.extend(content);
    parent
}

fn child_mut(parent: &mut Element, index: usize) -> &mut Element {
    match &mut parent.children[index] {
        XmlNode::Element(element) => element,
        XmlNode::Leaf(_) => unreachable!("only called with the index of an element"),
    }
}

/// A record has at most one `<notes>`, so further ones extend it.
fn add_note(record: &mut Element, content: Vec<XmlNode>) {
    let is_notes = |c: &XmlNode| c.as_element().is_some_and(|e| e.name == "notes");
    match record.children.iter().position(is_notes) {
        Some(index) => {
            let notes = child_mut(record, index);
            notes.children.push(XmlNode::text("\r"));
            notes.children.extend(content);
        }
        None => {
            add(record, "notes", content);
        }
    }
}

/// The children of `<record>` and of its containers in the order of
/// EndNote's DTD (as also listed in Zotero's EndNote XML translator).
const ORDER: [&str; 90] = [
    "database",
    "source-app",
    "rec-number",
    "foreign-keys",
    "ref-type",
    "contributors",
    "authors",
    "secondary-authors",
    "tertiary-authors",
    "subsidiary-authors",
    "translated-authors",
    "auth-address",
    "auth-affiliaton",
    "titles",
    "title",
    "secondary-title",
    "tertiary-title",
    "alt-title",
    "short-title",
    "translated-title",
    "periodical",
    "full-title",
    "abbr-1",
    "abbr-2",
    "abbr-3",
    "alt-periodical",
    "pages",
    "volume",
    "number",
    "issue",
    "secondary-volume",
    "secondary-issue",
    "num-vols",
    "edition",
    "section",
    "reprint-edition",
    "reprint-status",
    "keywords",
    "dates",
    "year",
    "pub-dates",
    "copyright-dates",
    "pub-location",
    "publisher",
    "orig-pub",
    "isbn",
    "accession-num",
    "call-num",
    "report-id",
    "coden",
    "electronic-resource-num",
    "abstract",
    "label",
    "image",
    "caption",
    "notes",
    "research-notes",
    "work-type",
    "reviewed-item",
    "availability",
    "remote-source",
    "meeting-place",
    "work-location",
    "work-extent",
    "pack-method",
    "size",
    "repro-ratio",
    "remote-database-name",
    "remote-database-provider",
    "language",
    "urls",
    "web-urls",
    "pdf-urls",
    "text-urls",
    "related-urls",
    "image-urls",
    "access-date",
    "modified-date",
    "custom1",
    "custom2",
    "custom3",
    "custom4",
    "custom5",
    "custom6",
    "custom7",
    "misc1",
    "misc2",
    "misc3",
    "keyword",
    "url",
];

fn sort_children(record: &mut Element) {
    let rank = |node: &XmlNode| {
        let name = node.as_element().map(|e| e.name.as_str());
        ORDER
            .iter()
            .position(|o| Some(*o) == name)
            .unwrap_or(ORDER.len())
    };
    record.children.sort_by_key(rank);
    for child in &mut record.children {
        if let XmlNode::Element(child) = child
            && is_container(&child.name)
        {
            child.children.sort_by_key(rank);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emit_str(doc: &Document) -> String {
        String::from_utf8(emit(doc).unwrap().value).unwrap()
    }

    fn field(role: &str, content: &[&str]) -> Node {
        Node::new(node::BIBLIOGRAPHY_FIELD)
            .prop(prop::FIELD_ROLE, role)
            .children(
                content
                    .iter()
                    .map(|c| Node::new(node::TEXT).prop(prop::CONTENT, *c)),
            )
    }

    /// The record for an entry, and how many warnings there were.
    fn record(entry: Node) -> (String, usize) {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(entry));
        let result = emit(&doc).unwrap();
        let xml = String::from_utf8(result.value).unwrap();
        let start = xml.find("<record>").unwrap();
        let end = xml.find("</records>").unwrap();
        (xml[start..end].to_string(), result.warnings.len())
    }

    const RECORD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xml><records><!--c--><record>\
        <database name=\"a\">b</database><ref-type name=\"Book Section\">5</ref-type>\
        <titles><title><style face=\"normal\" size=\"100%\">T</style></title></titles>\
        <dates><year>1999</year></dates><pages>1-2</pages></record></records></xml>";

    #[test]
    fn an_unchanged_record_survives_exactly() {
        let doc = crate::rescribe::read::parse(RECORD).unwrap().value;
        assert_eq!(emit_str(&doc), RECORD);
    }

    #[test]
    fn a_changed_record_is_rebuilt() {
        let mut doc = crate::rescribe::read::parse(RECORD).unwrap().value;
        let entry = &mut doc.content.children[0].children[1];
        entry.children.push(field("author", &["Jane", "Doe"]));
        let xml = emit_str(&doc);
        for expected in [
            "<authors><author>Jane Doe</author></authors>",
            "<titles><title>T</title></titles><pages>1-2</pages>",
            "<ref-type name=\"Book Section\">5</ref-type>",
        ] {
            assert!(xml.contains(expected), "{xml}");
        }
        assert!(!xml.contains("<label>"), "{xml}");
    }

    #[test]
    fn a_foreign_entry_uses_endnote_fields() {
        let entry = Node::new(node::BIBLIOGRAPHY_ENTRY)
            .prop("bibtex:entry-type", "article")
            .prop("bibtex:key", "doe")
            .children([
                field("title", &["T"]),
                field("container_title", &["J"]),
                field("misc", &["x"]).prop("bibtex:field", "howpublished"),
                field("misc", &["y"]).prop("bibtex:field", "note"),
            ]);
        assert_eq!(
            record(entry),
            (
                "<record><rec-number>1</rec-number><ref-type name=\"Journal Article\">17\
                 </ref-type><titles><title>T</title><secondary-title>J</secondary-title>\
                 </titles><label>doe</label><notes>howpublished: x&#13;y</notes></record>"
                    .to_string(),
                1
            )
        );
    }

    #[test]
    fn types_are_mapped_or_reported() {
        for (key, name, expected, warnings) in [
            ("ris:type", "CASE", "<ref-type name=\"Case\">7<", 0),
            (
                "csl:type",
                "legislation",
                "<ref-type name=\"Statute\">31<",
                0,
            ),
            (
                "bibtex:entry-type",
                "misc",
                "<ref-type name=\"Generic\">13<",
                0,
            ),
            ("csl:type", "treaty", "<ref-type name=\"Generic\">13<", 1),
        ] {
            let (xml, count) = record(Node::new(node::BIBLIOGRAPHY_ENTRY).prop(key, name));
            assert!(xml.contains(expected), "{xml}");
            assert_eq!(count, warnings, "{name}");
        }
    }

    #[test]
    fn elements_depend_on_the_type() {
        let entry = |csl_type: &str, field: Node| {
            record(
                Node::new(node::BIBLIOGRAPHY_ENTRY)
                    .prop("csl:type", csl_type)
                    .child(field),
            )
        };
        let id = |scheme: &str| field("identifier", &["1"]).prop(prop::FIELD_SCHEME, scheme);
        for (csl_type, field, expected, warnings) in [
            (
                "book",
                field("editor", &["E"]),
                "<tertiary-authors><author>E<",
                0,
            ),
            (
                "chapter",
                field("editor", &["E"]),
                "<secondary-authors><author>E<",
                0,
            ),
            (
                "paper-conference",
                field("container_title", &["P"]),
                "<custom3>P<",
                0,
            ),
            (
                "report",
                field("container_title", &["P"]),
                "<secondary-title>P<",
                1,
            ),
            ("article-journal", id("issn"), "<isbn>1<", 0),
            ("article-journal", id("isbn"), "<isbn>1<", 1),
            ("book", id("url"), "<web-urls><url>1<", 0),
        ] {
            let (xml, count) = entry(csl_type, field);
            assert!(xml.contains(expected), "{xml}");
            assert_eq!(count, warnings, "{xml}");
        }
    }

    #[test]
    fn styles_survive_a_rebuild() {
        let title = "<style face=\"bold\" font=\"Symbol\" size=\"10\" charset=\"2\">a</style>";
        let xml = format!(
            "<xml><records><record><titles><title>{title}</title></titles><notes>x&#xD;y</notes>\
             </record></records></xml>"
        );
        let mut doc = crate::rescribe::read::parse(&xml).unwrap().value;
        let entry = &mut doc.content.children[0].children[0];
        entry.children.push(field("publisher", &["P"]));
        let xml = emit_str(&doc);
        assert!(xml.contains(title), "{xml}");
        assert!(xml.contains("<notes>x&#13;y</notes>"), "{xml}");
    }

    #[test]
    fn new_records_get_unused_numbers() {
        let xml = "<xml><records><record><rec-number>1</rec-number></record></records></xml>";
        let mut doc = crate::rescribe::read::parse(xml).unwrap().value;
        let entries = &mut doc.content.children[0].children;
        entries.push(Node::new(node::BIBLIOGRAPHY_ENTRY));
        let xml = emit_str(&doc);
        assert!(xml.contains("<rec-number>2</rec-number>"), "{xml}");
    }

    #[test]
    fn warns_about_what_is_lost() {
        let link = Node::new(node::LINK)
            .prop(prop::URL, "u")
            .child(Node::new(node::TEXT).prop(prop::CONTENT, "x"));
        let title =
            |child| Node::new(node::BIBLIOGRAPHY_ENTRY).child(field("title", &[]).child(child));
        let code = Node::new(node::CODE).prop(prop::CONTENT, "x");
        let month = HashMap::from([("month".to_string(), PropValue::Int(5))]);
        for entry in [
            title(link),
            title(code),
            Node::new(node::BIBLIOGRAPHY_ENTRY).prop("x:y", "z"),
            Node::new(node::BIBLIOGRAPHY_ENTRY).prop(prop::DATE, PropValue::Map(month)),
        ] {
            assert_eq!(record(entry).1, 1);
        }
        let mut doc = Document::new();
        doc.metadata.set("title", "T");
        assert_eq!(emit(&doc).unwrap().warnings.len(), 1);
    }
}
