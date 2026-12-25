//! rescribe → DocBook 5 writer.
//!
//! Translates rescribe's document IR into `crate::DocBookDoc`, which
//! `crate::emit` serializes.
//!
//! ```
//! use docbook_fmt::rescribe::emit;
//! use rescribe_core::{Document, Node, Properties};
//!
//! let doc = Document {
//!     content: Node::new("document"),
//!     resources: Default::default(),
//!     metadata: Properties::new(),
//!     source: None,
//! };
//!
//! let result = emit(&doc).unwrap();
//! let xml = String::from_utf8(result.value).unwrap();
//! ```

use std::collections::{BTreeSet, HashMap, HashSet};

use super::read::{
    ATTR_PREFIX, ATTR_SOURCES, DOCBOOK_NS, INFO_ATTR_PREFIX, INFO_EXTRA, NUMERATIONS, XLINK_NS,
    is_division,
};
use crate::chars::{is_name, is_name_char};
use crate::{Attribute, DocBookDoc, Node as DbNode, Span, XmlDecl};
use rescribe_core::{
    ConversionResult, Document, EmitError, FidelityWarning, Node, PropValue, Properties, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

/// Emit a document to DocBook XML.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = DocWriter::default();
    writer.collect_targets(&doc.content);

    let info = writer.info(&doc.metadata);
    let content = doc.content.children.as_slice();
    let mut root = match content {
        [only] if is_root(only) || doc.metadata.contains("docbook:root") => {
            let mut nodes = writer.node(only, false);
            // The root gets attributes, so it must be an element.
            if let [DbNode::Raw { content, .. }] = nodes.as_slice() {
                let parsed = crate::parse::parse_fragment(content);
                if parsed.len() == 1 && parsed[0].name().is_some() {
                    nodes = parsed;
                }
            }
            if nodes.len() == 1 && nodes[0].name().is_some() {
                nodes.swap_remove(0)
            } else {
                element("article", nodes)
            }
        }
        _ => element("article", writer.sections(content)),
    };
    if let DbNode::Element {
        attrs, children, ..
    } = &mut root
    {
        let mut all = vec![
            Attribute::new("xmlns", DOCBOOK_NS),
            Attribute::new("xmlns:xlink", XLINK_NS),
            Attribute::new("version", "5.0"),
        ];
        if let Some(lang) = doc.metadata.get_str("lang") {
            all.push(Attribute::new("xml:lang", lang));
        }
        for attr in std::mem::take(attrs) {
            set_attr(&mut all, attr);
        }
        *attrs = all;
        if let Some(info) = info {
            // `<info>` follows titles that are outside it.
            let at = children
                .iter()
                .take_while(|c| matches!(c.name(), Some("title" | "subtitle" | "titleabbrev")))
                .count();
            children.insert(at, info);
        }
    }

    let mut nodes = match doc.metadata.get_str("docbook:prolog") {
        Some(prolog) => writer.prolog(prolog),
        None => vec![text("\n")],
    };
    nodes.push(root);
    nodes.extend(doc.metadata.get_str("docbook:epilog").map(raw));
    let (bytes, problems) = crate::emit_checked(&DocBookDoc {
        xml_decl: Some(XmlDecl {
            version: "1.0".to_string(),
            encoding: Some("UTF-8".to_string()),
            standalone: doc
                .metadata
                .get_str("docbook:standalone")
                .map(str::to_string),
            other: Vec::new(),
        }),
        nodes,
    });
    let mut warnings = writer.warnings();
    warnings.extend(problems.into_iter().map(|problem| {
        FidelityWarning::new(
            Severity::Major,
            WarningKind::FeatureLost("ill-formed-xml".to_string()),
            problem,
        )
    }));
    Ok(ConversionResult::with_warnings(bytes, warnings))
}

/// Whether a node becomes a root element, with no `<article>` around it.
fn is_root(node: &Node) -> bool {
    node.kind.as_str() == node::BIBLIOGRAPHY
        || (node.kind.as_str() == node::DIV && node.props.contains("docbook:tag"))
}

fn element(name: &str, children: Vec<DbNode>) -> DbNode {
    DbNode::Element {
        name: name.to_string(),
        attrs: Vec::new(),
        children,
        self_closing: true,
        span: Span::NONE,
    }
}

fn text(content: impl Into<String>) -> DbNode {
    DbNode::Text {
        content: content.into(),
        span: Span::NONE,
    }
}

fn raw(content: &str) -> DbNode {
    DbNode::Raw {
        content: content.to_string(),
        span: Span::NONE,
    }
}

/// Add attributes to an element, where they have a value.
fn with_attrs(mut element: DbNode, values: &[(&str, Option<&str>)]) -> DbNode {
    if let DbNode::Element { attrs, .. } = &mut element {
        for (name, value) in values {
            if let Some(value) = value {
                set_attr(attrs, Attribute::new(*name, *value));
            }
        }
    }
    element
}

fn set_attr(attrs: &mut Vec<Attribute>, attr: Attribute) {
    match attrs.iter_mut().find(|a| a.name == attr.name) {
        Some(existing) => *existing = attr,
        None => attrs.push(attr),
    }
}

/// An id for a footnote's label, which can be any text.
fn footnote_id(label: &str) -> String {
    xml_id(label, "fn-")
}

/// `text`, or a similar name that starts with `prefix` if it can't be an
/// `xml:id`.
fn xml_id(text: &str, prefix: &str) -> String {
    if is_name(text) && !text.contains(':') {
        return text.to_string();
    }
    let mut id = prefix.to_string();
    for c in text.chars() {
        if is_name_char(c) && !matches!(c, ':' | '_') {
            id.push(c);
        } else {
            id.push_str(&format!("_{:x}", c as u32));
        }
    }
    id
}

/// The rest of a DOCTYPE that refers to a DTD of DocBook 4 or earlier,
/// without that reference: the output is DocBook 5. `None` for others.
fn without_old_dtd(doctype: &str) -> Option<String> {
    let (name, rest) = doctype.split_once(|c: char| c.is_ascii_whitespace())?;
    let mut rest = rest.trim_start();
    let count = match rest.get(..6)? {
        "PUBLIC" => 2,
        "SYSTEM" => 1,
        _ => return None,
    };
    rest = &rest[6..];
    let mut is_old = false;
    for _ in 0..count {
        rest = rest.trim_start();
        let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let (literal, after) = rest[1..].split_once(quote)?;
        let literal = literal.to_ascii_lowercase();
        is_old |= literal.contains("docbook") && !literal.contains("5.");
        rest = after;
    }
    is_old.then(|| format!("{name} {}", rest.trim()))
}

/// Kinds that are written as inline content.
fn is_inline(node: &Node) -> bool {
    matches!(
        node.kind.as_str(),
        node::TEXT
            | node::EMPHASIS
            | node::STRONG
            | node::STRIKEOUT
            | node::UNDERLINE
            | node::SUBSCRIPT
            | node::SUPERSCRIPT
            | node::SMALL_CAPS
            | node::ALL_CAPS
            | node::HIDDEN
            | node::QUOTED
            | node::CITE
            | node::CODE
            | node::LINK
            | node::IMAGE
            | node::LINE_BREAK
            | node::SOFT_BREAK
            | node::SPAN
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | "math_inline"
    )
}

/// Inline nodes that can also be on their own between blocks.
fn stands_alone(node: &Node) -> bool {
    match node.kind.as_str() {
        node::IMAGE | node::RAW_INLINE | node::SOFT_BREAK => true,
        node::SPAN => node.props.contains("docbook:tag"),
        node::TEXT => content(node).trim().is_empty(),
        _ => false,
    }
}

fn is_heading(node: &Node) -> bool {
    node.kind.as_str() == node::HEADING && node.props.get_str("docbook:tag") != Some("bridgehead")
}

fn content(node: &Node) -> &str {
    node.props.get_str(prop::CONTENT).unwrap_or_default()
}

fn heading_level(node: &Node) -> i64 {
    node.props.get_int(prop::LEVEL).unwrap_or(1)
}

/// Replace wrappers that have no element of their own by their children.
fn flatten<'a>(nodes: &'a [Node], out: &mut Vec<&'a Node>, writer: &mut DocWriter<'_>) {
    for node in nodes {
        let is_wrapper = match node.kind.as_str() {
            node::DOCUMENT => true,
            node::DIV => {
                !node.props.contains("docbook:tag")
                    && node.props.get_str("html:class") != Some("abstract")
            }
            _ => false,
        };
        if is_wrapper {
            writer.note_props(node);
            if node.props.contains(prop::ID) {
                writer.lost.insert("the id of a div".to_string());
            }
            flatten(&node.children, out, writer);
        } else {
            out.push(node);
        }
    }
}

#[derive(Default)]
struct DocWriter<'a> {
    footnotes: HashMap<&'a str, &'a Node>,
    /// Labels that a footnote reference has.
    referenced: HashSet<&'a str>,
    /// Labels of the footnotes that are defined within running text. They
    /// stay there; the others are written at the first reference.
    in_text: HashSet<&'a str>,
    /// Labels of the footnotes already written.
    placed: HashSet<&'a str>,
    ids: HashSet<&'a str>,
    /// The table being written has rows of `<th>` and `<td>`.
    html_table: bool,
    unsupported_props: BTreeSet<String>,
    unsupported_kinds: BTreeSet<String>,
    lost: BTreeSet<String>,
    /// Sentences about what was written differently.
    changed: BTreeSet<String>,
}

impl<'a> DocWriter<'a> {
    fn warnings(self) -> Vec<FidelityWarning> {
        let props = self.unsupported_props.into_iter().map(|key| {
            let message = format!("DocBook has no equivalent of the property `{key}`");
            (WarningKind::UnsupportedProperty(key), message)
        });
        let kinds = self.unsupported_kinds.into_iter().map(|kind| {
            let message = format!("DocBook has no equivalent of `{kind}`; kept its content only");
            (WarningKind::UnsupportedNode(kind), message)
        });
        let lost = self.lost.into_iter().map(|what| {
            let message = format!("dropped {what}");
            (WarningKind::FeatureLost(what), message)
        });
        let changed = self
            .changed
            .into_iter()
            .map(|message| (WarningKind::FeatureLost("changed".to_string()), message));
        props
            .chain(kinds)
            .chain(lost)
            .chain(changed)
            .map(|(kind, message)| FidelityWarning::new(Severity::Minor, kind, message))
            .collect()
    }

    /// Find the footnotes and ids that other nodes can refer to.
    fn collect_targets(&mut self, node: &'a Node) {
        self.ids.extend(node.props.get_str(prop::ID));
        if node.kind.as_str() == node::FOOTNOTE_REF {
            self.referenced.extend(node.props.get_str(prop::LABEL));
        }
        let is_text = node.kind.as_str() == node::PARAGRAPH || node.children.iter().any(is_inline);
        for child in &node.children {
            if child.kind.as_str() == node::FOOTNOTE_DEF
                && let Some(label) = child.props.get_str(prop::LABEL)
                && !self.footnotes.contains_key(label)
            {
                self.footnotes.insert(label, child);
                if is_text {
                    self.in_text.insert(label);
                }
            }
            self.collect_targets(child);
        }
    }

    /// Write what comes before the root element.
    fn prolog(&mut self, source: &str) -> Vec<DbNode> {
        let mut nodes = crate::parse::parse_fragment(source);
        nodes.retain_mut(|node| {
            if let DbNode::Doctype { content, .. } = node
                && let Some(rest) = without_old_dtd(content)
            {
                self.changed.insert(
                    "removed the reference to the DocBook 4 DTD, since the output is DocBook 5"
                        .to_string(),
                );
                *content = rest;
                return content.contains('[');
            }
            true
        });
        nodes
    }

    /// The `xml:id` for an id, which can be any text.
    fn id(&mut self, id: &str) -> String {
        let name = xml_id(id, "id-");
        if name != id {
            self.changed.insert(format!(
                "the id `{id}` isn't a valid XML id; it was written as `{name}`"
            ));
        }
        name
    }

    /// Record the properties that this writer has no use for.
    fn note_props(&mut self, node: &Node) {
        for (key, _) in node.props.iter() {
            let known = key.starts_with("docbook:")
                || matches!(
                    key.as_str(),
                    prop::LEVEL
                        | prop::ORDERED
                        | prop::LANGUAGE
                        | prop::URL
                        | prop::TITLE
                        | prop::ALT
                        | prop::CONTENT
                        | prop::ID
                        | prop::START
                        | prop::LIST_STYLE
                        | prop::TIGHT
                        | prop::FORMAT
                        | prop::QUOTE_TYPE
                        | prop::LABEL
                        | prop::COLSPAN
                        | prop::ROWSPAN
                        | prop::FIELD_ROLE
                        | prop::FIELD_SCHEME
                        | prop::DATE
                        | "math:source"
                        | "math:format"
                        | "html:tag"
                )
                || (key == prop::ALIGN && node.kind.as_str() == "docbook:colspec")
                || (key == "html:class" && node.props.get_str(key) == Some("abstract"));
            if !known {
                self.unsupported_props.insert(key.clone());
            }
        }
    }

    /// Build `<info>` from metadata. A `{field}_raw` entry holds the field's
    /// XML, and wins over its text.
    fn info(&mut self, metadata: &Properties) -> Option<DbNode> {
        let mut fields: Vec<_> = metadata.iter().collect();
        // Titles come first, as the content model wants. The map's order is
        // random, so sort the rest.
        fields.sort_unstable_by_key(|(key, _)| (!key.starts_with("title"), key.as_str()));
        let mut children = Vec::new();
        let mut attrs = Vec::new();
        for (key, value) in fields {
            if let Some(name) = key.strip_prefix(INFO_ATTR_PREFIX) {
                attrs.extend(metadata.get_str(key).map(|v| Attribute::new(name, v)));
                continue;
            }
            if key.starts_with("docbook:") || key == "lang" {
                continue;
            }
            if key.ends_with("_raw") {
                children.extend(metadata.get_str(key).map(raw));
                continue;
            }
            if metadata.contains(&format!("{key}_raw")) {
                continue;
            }
            let values: Vec<&str> = match value {
                PropValue::String(s) => vec![s],
                PropValue::List(items) => items
                    .iter()
                    .filter_map(|v| match v {
                        PropValue::String(s) => Some(s.as_str()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let field = |value: &str| {
                let value = vec![text(value)];
                Some(match key.as_str() {
                    "title" | "subtitle" | "date" | "pubdate" | "edition" | "releaseinfo" => {
                        element(key, value)
                    }
                    "author" | "authors" | "editor" => element(
                        if key == "editor" { "editor" } else { "author" },
                        vec![element("personname", value)],
                    ),
                    "publisher" => element("publisher", vec![element("publishername", value)]),
                    "abstract" | "description" => element("abstract", vec![element("para", value)]),
                    "keywords" => element("keywordset", vec![element("keyword", value)]),
                    _ => return None,
                })
            };
            let written: Vec<_> = values.into_iter().filter_map(field).collect();
            if written.is_empty() {
                self.unsupported_props.insert(key.clone());
            }
            children.extend(written);
        }
        children.extend(metadata.get_str(INFO_EXTRA).map(raw));
        if children.is_empty() && attrs.is_empty() {
            return None;
        }
        let mut info = element("info", children);
        if let DbNode::Element { attrs: all, .. } = &mut info {
            *all = attrs;
        }
        Some(info)
    }

    /// Write the content of a division of the document. A heading becomes a
    /// `<section>` around everything up to the next heading of its level.
    fn sections(&mut self, nodes: &'a [Node]) -> Vec<DbNode> {
        let mut flat = Vec::new();
        flatten(nodes, &mut flat, self);
        let mut out = Vec::new();
        // The sections around the current position, with their level.
        let mut open: Vec<(i64, DbNode)> = Vec::new();
        let mut rest = flat.as_slice();
        while let Some(&first) = rest.first() {
            let written = if is_heading(first) {
                while open.last().is_some_and(|(l, _)| *l >= heading_level(first)) {
                    close_section(&mut open, &mut out);
                }
                self.note_props(first);
                let title = element("title", self.inlines(&first.children));
                let mut section = element("section", vec![title]);
                self.common_attrs(first, &mut section);
                open.push((heading_level(first), section));
                rest = &rest[1..];
                continue;
            } else {
                let len = rest
                    .iter()
                    .position(|n| is_heading(n))
                    .unwrap_or(rest.len());
                let blocks;
                (blocks, rest) = rest.split_at(len);
                self.block_refs(blocks)
            };
            match open.last_mut() {
                Some((_, DbNode::Element { children, .. })) => children.extend(written),
                _ => out.extend(written),
            }
        }
        while !open.is_empty() {
            close_section(&mut open, &mut out);
        }
        out
    }

    /// Write block content, with a `<para>` around inline nodes that are
    /// directly in it.
    fn blocks(&mut self, nodes: &'a [Node]) -> Vec<DbNode> {
        let mut flat = Vec::new();
        flatten(nodes, &mut flat, self);
        self.block_refs(&flat)
    }

    fn block_refs(&mut self, nodes: &[&'a Node]) -> Vec<DbNode> {
        let mut out = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            let in_para = is_inline(run[0]) && !run.iter().all(|n| stands_alone(n));
            let mut written = Vec::new();
            for node in run {
                written.extend(self.node(node, in_para));
            }
            if in_para {
                out.push(element("para", written));
            } else {
                out.extend(written);
            }
        }
        out
    }

    fn inlines(&mut self, nodes: &'a [Node]) -> Vec<DbNode> {
        nodes.iter().flat_map(|n| self.node(n, true)).collect()
    }

    /// Write content whose element allows both inline nodes and blocks.
    fn mixed(&mut self, nodes: &'a [Node]) -> Vec<DbNode> {
        nodes.iter().flat_map(|n| self.node(n, false)).collect()
    }

    /// Write a node. `inline` selects the inline element for kinds that have
    /// two.
    fn node(&mut self, node: &'a Node, inline: bool) -> Vec<DbNode> {
        self.note_props(node);
        if let Some(source) = node.props.get_str("docbook:raw") {
            return vec![raw(source)];
        }
        let mut out = self.convert(node, inline);
        match out.as_mut_slice() {
            // These have put the attributes where they belong.
            [element]
                if node.kind.as_str() == node::BIBLIOGRAPHY_FIELD
                    || element.name() == Some("footnote") => {}
            [element @ DbNode::Element { .. }] => self.common_attrs(node, element),
            _ => {
                if node.props.iter().any(|(k, _)| k.starts_with(ATTR_PREFIX)) {
                    self.lost
                        .insert(format!("the attributes of a `{}`", node.kind.as_str()));
                }
            }
        }
        out
    }

    /// Put back the attributes that the reader keeps for every element.
    fn common_attrs(&mut self, node: &Node, element: &mut DbNode) {
        // An image node has the attributes of its `imagedata`.
        let mut target = element;
        if node.kind.as_str() == node::IMAGE {
            while matches!(
                target.name(),
                Some("mediaobject" | "inlinemediaobject" | "imageobject")
            ) {
                let DbNode::Element { children, .. } = target else {
                    return;
                };
                let Some(first) = children.first_mut() else {
                    return;
                };
                target = first;
            }
        }
        let DbNode::Element { attrs, .. } = target else {
            return;
        };
        let has_language = matches!(node.kind.as_str(), node::CODE | node::CODE_BLOCK);
        for (name, key) in [
            ("xml:id", prop::ID),
            ("role", "docbook:role"),
            ("xml:lang", prop::LANGUAGE),
        ] {
            if let Some(value) = node.props.get_str(key)
                && !(has_language && key == prop::LANGUAGE)
            {
                let is_id = key == prop::ID && !node.props.contains(ATTR_SOURCES);
                let value = if is_id {
                    self.id(value)
                } else {
                    value.to_string()
                };
                set_attr(attrs, Attribute::new(name, value));
            }
        }
        let mut others: Vec<_> = node
            .props
            .iter()
            .filter_map(|(key, _)| Some((key.strip_prefix(ATTR_PREFIX)?, node.props.get_str(key)?)))
            .collect();
        others.sort_unstable();
        for (name, value) in others {
            set_attr(attrs, Attribute::new(name, value));
        }
        if let Some(PropValue::Map(sources)) = node.props.get(ATTR_SOURCES) {
            for attr in attrs {
                if let Some(PropValue::String(source)) = sources.get(&attr.value) {
                    attr.source = Some(source.clone());
                    attr.unresolved = true;
                }
            }
        }
    }

    fn convert(&mut self, node: &'a Node, inline: bool) -> Vec<DbNode> {
        let props = &node.props;
        let kids = node.children.as_slice();
        let tag = props.get_str("docbook:tag");
        let one = match node.kind.as_str() {
            node::TEXT => text(content(node)),
            node::SOFT_BREAK => text(" "),
            node::LINE_BREAK => element("sbr", vec![]),
            node::EMPHASIS => element("emphasis", self.inlines(kids)),
            node::STRONG => self.emphasis("strong", kids),
            // DocBook has no elements for these. The roles are the ones that
            // its stylesheets and Pandoc use.
            node::STRIKEOUT => self.emphasis("strikethrough", kids),
            node::UNDERLINE => self.emphasis("underline", kids),
            node::SMALL_CAPS => self.emphasis("smallcaps", kids),
            node::SUBSCRIPT => element("subscript", self.inlines(kids)),
            node::SUPERSCRIPT => element("superscript", self.inlines(kids)),
            node::QUOTED => {
                let single = props.get_str(prop::QUOTE_TYPE) == Some("single");
                with_attrs(
                    element("quote", self.inlines(kids)),
                    &[("role", single.then_some("single"))],
                )
            }
            node::CODE => {
                let mut children = vec![text(content(node))];
                children.extend(self.inlines(kids));
                with_attrs(
                    element(tag.unwrap_or("code"), children),
                    &[("language", props.get_str(prop::LANGUAGE))],
                )
            }
            node::LINK => self.link(node),
            node::IMAGE => {
                let data = with_attrs(
                    element("imagedata", vec![]),
                    &[("fileref", props.get_str(prop::URL))],
                );
                let mut children = vec![element("imageobject", vec![data])];
                if let Some(alt) = props.get_str(prop::ALT).filter(|a| !a.is_empty()) {
                    children.push(element(
                        "textobject",
                        vec![element("phrase", vec![text(alt)])],
                    ));
                }
                if props.contains(prop::TITLE) {
                    self.unsupported_props.insert(prop::TITLE.to_string());
                }
                if inline {
                    element("inlinemediaobject", children)
                } else {
                    element("mediaobject", children)
                }
            }
            node::SPAN => match tag {
                Some("mathml-raw") => raw(content(node)),
                Some("co") => with_attrs(
                    element("co", self.inlines(kids)),
                    &[("label", props.get_str("docbook:label"))],
                ),
                Some(tag @ ("area" | "areaset" | "areaspec")) => {
                    let map = props
                        .get("docbook:area")
                        .or_else(|| props.get("docbook:areas"));
                    match map {
                        Some(PropValue::Map(map)) => area(tag, map),
                        _ => element(tag, self.mixed(kids)),
                    }
                }
                Some(tag) => element(tag, self.mixed(kids)),
                None if [prop::ID, "docbook:role", prop::LANGUAGE]
                    .iter()
                    .any(|key| props.contains(key)) =>
                {
                    element("phrase", self.inlines(kids))
                }
                None => return self.inlines(kids),
            },
            node::RAW_INLINE | node::RAW_BLOCK => {
                if let Some(name) = props.get_str("docbook:entity") {
                    return vec![DbNode::EntityRef {
                        name: name.to_string(),
                        expansion: None,
                        span: Span::NONE,
                    }];
                }
                match props.get_str(prop::FORMAT) {
                    Some("docbook") => raw(content(node)),
                    format => {
                        let format = format.unwrap_or("unknown");
                        self.lost
                            .insert(format!("raw content in format `{format}`"));
                        return self.mixed(kids);
                    }
                }
            }
            node::FOOTNOTE_REF => {
                let Some(label) = props.get_str(prop::LABEL) else {
                    self.lost
                        .insert("a footnote reference with no label".into());
                    return Vec::new();
                };
                let definition = self.footnotes.get(label).copied();
                match definition {
                    Some(definition)
                        if !self.in_text.contains(label) && self.placed.insert(label) =>
                    {
                        self.footnote(definition)
                    }
                    Some(_) => with_attrs(
                        element("footnoteref", vec![]),
                        &[("linkend", Some(&footnote_id(label)))],
                    ),
                    None => with_attrs(element("footnoteref", vec![]), &[("linkend", Some(label))]),
                }
            }
            node::FOOTNOTE_DEF => {
                // In running text, or without references, it is written here.
                if props.get_str(prop::LABEL).is_some_and(|label| {
                    self.referenced.contains(label) && !self.in_text.contains(label)
                }) {
                    return Vec::new();
                }
                self.footnote(node)
            }
            "math_inline" => element("inlineequation", self.equation(node, true)),
            "math_display" => {
                let has_title = kids.iter().any(|c| c.kind.as_str() == node::CAPTION);
                let name = if has_title {
                    "equation"
                } else {
                    "informalequation"
                };
                element(name, self.equation(node, false))
            }

            node::PARAGRAPH => element(tag.unwrap_or("para"), self.inlines(kids)),
            node::HEADING => {
                let renderas = format!("sect{}", (heading_level(node) - 1).clamp(1, 5));
                with_attrs(
                    element("bridgehead", self.inlines(kids)),
                    &[("renderas", Some(&renderas))],
                )
            }
            node::DIV => match tag {
                Some("programlistingco") => {
                    let areaspec =
                        kids.iter()
                            .find_map(|c| match c.props.get("docbook:areaspec") {
                                Some(PropValue::Map(map)) => Some(area("areaspec", map)),
                                _ => None,
                            });
                    let mut children: Vec<_> = areaspec.into_iter().collect();
                    children.extend(self.mixed(kids));
                    element("programlistingco", children)
                }
                Some("entrytbl") => element("entrytbl", self.table_groups(kids)),
                Some(tag) if is_division(tag) => element(tag, self.division(kids)),
                Some(tag) => with_attrs(
                    element(tag, self.mixed(kids)),
                    &[("defaultlabel", props.get_str("docbook:qanda-defaultlabel"))],
                ),
                None if props.get_str("html:class") == Some("abstract") => {
                    element("abstract", self.blocks(kids))
                }
                None => return self.blocks(kids),
            },
            node::DOCUMENT => return self.blocks(kids),
            node::CAPTION => element("title", self.title(kids)),
            "figcaption" => element("caption", self.mixed(kids)),
            node::BLOCKQUOTE => element(
                props.get_str("docbook:type").unwrap_or("blockquote"),
                self.blocks(kids),
            ),
            "docbook:attribution" => element("attribution", self.inlines(kids)),
            node::LIST => self.list(node),
            node::LIST_ITEM => with_attrs(
                element(tag.unwrap_or("listitem"), self.blocks(kids)),
                &[("arearefs", props.get_str("docbook:arearefs"))],
            ),
            node::DEFINITION_LIST => return self.definition_list(node),
            node::DEFINITION_TERM => element("term", self.inlines(kids)),
            node::DEFINITION_DESC => element("listitem", self.blocks(kids)),
            node::CODE_BLOCK => with_attrs(
                element(
                    tag.unwrap_or("programlisting"),
                    verbatim(content(node), props.get("docbook:callout-markers")),
                ),
                &[("language", props.get_str(prop::LANGUAGE))],
            ),
            node::FIGURE => self.figure(node),
            node::TABLE => self.table(node),
            node::TABLE_ROW if self.html_table => element("tr", self.mixed(kids)),
            node::TABLE_ROW => element("row", self.mixed(kids)),
            node::TABLE_CELL | node::TABLE_HEADER if self.html_table => {
                let is_header = node.kind.as_str() == node::TABLE_HEADER;
                let span = |key: &str| {
                    let n = props.get_int(key).filter(|n| *n > 1);
                    n.map(|n| n.to_string())
                };
                let (colspan, rowspan) = (span(prop::COLSPAN), span(prop::ROWSPAN));
                with_attrs(
                    element(if is_header { "th" } else { "td" }, self.mixed(kids)),
                    &[
                        ("colspan", colspan.as_deref()),
                        ("rowspan", rowspan.as_deref()),
                    ],
                )
            }
            node::TABLE_CELL | node::TABLE_HEADER => {
                let morerows = props
                    .get_int(prop::ROWSPAN)
                    .filter(|n| *n > 1)
                    .map(|n| (n - 1).to_string());
                with_attrs(
                    element("entry", self.mixed(kids)),
                    &[
                        ("morerows", morerows.as_deref()),
                        ("namest", props.get_str("docbook:namest")),
                        ("nameend", props.get_str("docbook:nameend")),
                    ],
                )
            }
            "docbook:colspec" => with_attrs(
                element("colspec", vec![]),
                &[
                    ("colname", props.get_str("docbook:colname")),
                    ("colnum", props.get_str("docbook:colnum")),
                    ("colwidth", props.get_str("docbook:colwidth")),
                    ("align", props.get_str(prop::ALIGN)),
                ],
            ),
            node::BIBLIOGRAPHY => element("bibliography", self.division(kids)),
            node::BIBLIOGRAPHY_ENTRY => self.bibliography_entry(node),
            node::BIBLIOGRAPHY_FIELD => return vec![self.bibliography_field(node)],

            kind => {
                self.unsupported_kinds.insert(kind.to_string());
                let mut out = Vec::new();
                if let Some(content) = props.get_str(prop::CONTENT) {
                    out.push(text(content));
                }
                out.extend(if inline {
                    self.inlines(kids)
                } else {
                    self.blocks(kids)
                });
                return out;
            }
        };
        vec![one]
    }

    fn emphasis(&mut self, role: &str, kids: &'a [Node]) -> DbNode {
        with_attrs(
            element("emphasis", self.inlines(kids)),
            &[("role", Some(role))],
        )
    }

    /// Write a caption's content as a `<title>`, which can only be inline.
    fn title(&mut self, kids: &'a [Node]) -> Vec<DbNode> {
        kids.iter()
            .flat_map(|child| match child.kind.as_str() {
                node::PARAGRAPH => self.inlines(&child.children),
                _ => self.node(child, true),
            })
            .collect()
    }

    /// A division whose title the reader made a heading.
    fn division(&mut self, kids: &'a [Node]) -> Vec<DbNode> {
        let Some(at) = kids.iter().position(is_heading) else {
            return self.sections(kids);
        };
        let mut out = self.sections(&kids[..at]);
        let mut title = element("title", self.inlines(&kids[at].children));
        self.common_attrs(&kids[at], &mut title);
        out.push(title);
        out.extend(self.sections(&kids[at + 1..]));
        out
    }

    fn footnote(&mut self, node: &'a Node) -> DbNode {
        let id = node.props.get_str(prop::LABEL).map(footnote_id);
        let mut footnote = element("footnote", self.blocks(&node.children));
        self.common_attrs(node, &mut footnote);
        // `footnoteref`s use the label.
        with_attrs(footnote, &[("xml:id", id.as_deref())])
    }

    fn link(&mut self, node: &'a Node) -> DbNode {
        let props = &node.props;
        let tag = props.get_str("docbook:tag");
        if tag == Some("anchor") {
            return element("anchor", vec![]);
        }
        let target = props
            .get_str(prop::URL)
            .and_then(|url| url.strip_prefix('#'))
            .filter(|target| self.ids.contains(target))
            .map(|target| format!("#{}", xml_id(target, "id-")));
        let url = target.as_deref().or(props.get_str(prop::URL));
        let mut children = self.inlines(&node.children);
        let mut attrs = vec![("xlink:href", url)];
        if tag == Some("xref")
            && let Some(target) = url.and_then(|u| u.strip_prefix('#'))
        {
            attrs = vec![("linkend", Some(target))];
            // The reader fills in the target's name for the generated text.
            if matches!(children.as_slice(), [DbNode::Text { content, .. }] if content == target) {
                children.clear();
            }
        }
        attrs.extend([
            ("xlink:type", props.get_str("docbook:xlink-type")),
            ("xlink:role", props.get_str("docbook:xlink-role")),
            ("xlink:title", props.get_str(prop::TITLE)),
        ]);
        let name = if tag == Some("xref") { "xref" } else { "link" };
        with_attrs(element(name, children), &attrs)
    }

    /// The content of an equation: a title, then images, MathML, or a
    /// `<mathphrase>` with everything else.
    fn equation(&mut self, node: &'a Node, inline: bool) -> Vec<DbNode> {
        let mut out = Vec::new();
        let mut phrase = Vec::new();
        for child in &node.children {
            let is_alt = child.props.get_str("docbook:tag") == Some("alt");
            match child.kind.as_str() {
                node::CAPTION | node::IMAGE => out.extend(self.node(child, inline)),
                _ if is_alt => out.extend(self.node(child, inline)),
                _ => phrase.extend(self.node(child, true)),
            }
        }
        if let Some(source) = node.props.get_str("math:source") {
            match node.props.get_str("math:format") {
                Some("mathml") => out.push(raw(source)),
                format => {
                    let role = with_attrs(
                        element("mathphrase", vec![text(source)]),
                        &[("role", format)],
                    );
                    out.push(role);
                }
            }
        }
        if !phrase.is_empty() {
            out.push(element("mathphrase", phrase));
        }
        out
    }

    fn list(&mut self, node: &'a Node) -> DbNode {
        let props = &node.props;
        let children = self.mixed(&node.children);
        let ordered = props.get_bool(prop::ORDERED).unwrap_or(false);
        let name = match props.get_str("docbook:tag") {
            Some(tag) => tag,
            None if ordered => "orderedlist",
            None => "itemizedlist",
        };
        let list = element(name, children);
        if props.contains("docbook:tag") {
            return list;
        }
        let spacing = props
            .get_bool(prop::TIGHT)
            .map(|tight| if tight { "compact" } else { "normal" });
        let start = props.get_int(prop::START).map(|n| n.to_string());
        let style = props.get_str(prop::LIST_STYLE).map(|style| {
            NUMERATIONS
                .iter()
                .find(|(_, css)| *css == style)
                .map_or(style, |(docbook, _)| docbook)
        });
        with_attrs(
            list,
            &[
                ("spacing", spacing),
                ("numeration", style.filter(|_| ordered)),
                ("startingnumber", start.as_deref().filter(|_| ordered)),
            ],
        )
    }

    /// Definition lists are flat: runs of terms, each followed by a run of
    /// descriptions. Each such pair of runs is one entry. The entries of a
    /// `<qandaset>` have no list element around them.
    fn definition_list(&mut self, node: &'a Node) -> Vec<DbNode> {
        let qanda = node.props.get_str("docbook:list-kind") == Some("qanda");
        let (entry, term, desc) = if qanda {
            ("qandaentry", "question", "answer")
        } else {
            ("varlistentry", "term", "listitem")
        };
        let mut out = Vec::new();
        let mut current = Vec::new();
        let mut has_desc = false;
        for child in &node.children {
            let kind = child.kind.as_str();
            let is_term = kind == node::DEFINITION_TERM;
            let is_desc = kind == node::DEFINITION_DESC;
            if (is_term && has_desc) || (!is_term && !is_desc) {
                if !current.is_empty() {
                    out.push(element(entry, std::mem::take(&mut current)));
                }
                has_desc = false;
            }
            if !is_term && !is_desc {
                out.extend(self.node(child, false));
                continue;
            }
            has_desc |= is_desc;
            self.note_props(child);
            if let Some(source) = child.props.get_str("docbook:raw") {
                current.push(raw(source));
                continue;
            }
            let mut written = if is_term && !qanda {
                element(term, self.title(&child.children))
            } else {
                let name = if is_term { term } else { desc };
                element(name, self.blocks(&child.children))
            };
            self.common_attrs(child, &mut written);
            current.push(written);
        }
        if !current.is_empty() {
            out.push(element(entry, current));
        }
        if qanda {
            return out;
        }
        vec![element("variablelist", out)]
    }

    fn figure(&mut self, node: &'a Node) -> DbNode {
        if let Some(tag) = node.props.get_str("docbook:tag") {
            return element(tag, self.mixed(&node.children));
        }
        // `<figure>` requires a title, and it comes first.
        let is_caption = |n: &&Node| matches!(n.kind.as_str(), node::CAPTION | "figcaption");
        let caption = node.children.iter().find(is_caption);
        let mut children = Vec::new();
        for child in &node.children {
            if caption.is_some_and(|c| std::ptr::eq(c, child)) {
                children.insert(0, element("title", self.title(&child.children)));
            } else {
                // Some formats put a figure's image in a paragraph.
                let content = match child.children.as_slice() {
                    [only]
                        if child.kind.as_str() == node::PARAGRAPH
                            && only.kind.as_str() == node::IMAGE =>
                    {
                        only
                    }
                    _ => child,
                };
                children.extend(self.blocks(std::slice::from_ref(content)));
            }
        }
        let name = if caption.is_some() {
            "figure"
        } else {
            "informalfigure"
        };
        element(name, children)
    }

    fn table(&mut self, node: &'a Node) -> DbNode {
        let props = &node.props;
        let was_html = props.get_str("docbook:table-model") == Some("html");
        let is_html = was_html || needs_html(&node.children);
        let outer = std::mem::replace(&mut self.html_table, is_html);
        let mut title = None;
        let mut before = Vec::new();
        let mut after = Vec::new();
        for child in &node.children {
            match child.kind.as_str() {
                node::CAPTION if title.is_none() => {
                    let mut element = element("title", self.title(&child.children));
                    self.common_attrs(child, &mut element);
                    title = Some(element);
                }
                "figcaption" if !is_html => after.extend(self.node(child, false)),
                kind if is_table_part(kind) => {}
                _ => before.extend(self.node(child, false)),
            }
        }
        if title.is_none() {
            title = props
                .get_str(prop::TITLE)
                .map(|t| element("title", vec![text(t)]));
        }
        let name = if title.is_some() {
            "table"
        } else {
            "informaltable"
        };
        // A table of HTML's kind has a caption where others have a title.
        if is_html
            && !was_html
            && let Some(DbNode::Element { name, .. }) = &mut title
        {
            *name = "caption".to_string();
        }
        let mut children: Vec<_> = title.into_iter().collect();
        children.append(&mut before);
        if is_html {
            children.extend(self.html_rows(&node.children, was_html));
        } else {
            children.push(self.tgroup(&node.children));
        }
        self.html_table = outer;
        children.append(&mut after);
        with_attrs(
            element(name, children),
            &[
                ("frame", props.get_str("docbook:frame")),
                ("colsep", props.get_str("docbook:colsep")),
                ("rowsep", props.get_str("docbook:rowsep")),
            ],
        )
    }

    /// The rows of a table with HTML's elements. `was_html` says that the
    /// reader has marked the rows that are in a group.
    fn html_rows(&mut self, nodes: &'a [Node], was_html: bool) -> Vec<DbNode> {
        let mut rows = Vec::new();
        table_rows(nodes, None, &mut rows);
        let is_grouped = rows.iter().any(|(group, row)| {
            row.props.contains("docbook:row-group") || (!was_html && *group != RowGroup::Body)
        });
        let mut out = Vec::new();
        for run in rows.chunk_by(|(a, _), (b, _)| a == b) {
            let written: Vec<_> = run
                .iter()
                .flat_map(|(_, row)| self.node(row, false))
                .collect();
            if is_grouped {
                let name = match run[0].0 {
                    RowGroup::Head => "thead",
                    RowGroup::Foot => "tfoot",
                    RowGroup::Body => "tbody",
                };
                out.push(element(name, written));
            } else {
                out.extend(written);
            }
        }
        out
    }

    fn tgroup(&mut self, nodes: &'a [Node]) -> DbNode {
        let columns = column_count(nodes).to_string();
        with_attrs(
            element("tgroup", self.table_groups(nodes)),
            &[("cols", Some(&columns))],
        )
    }

    /// The content of a `<tgroup>`: `colspec*, thead?, tfoot?, tbody`.
    fn table_groups(&mut self, nodes: &'a [Node]) -> Vec<DbNode> {
        let mut rows = Vec::new();
        table_rows(nodes, None, &mut rows);
        // Each `colspec` with its column, from 1.
        let mut specs: Vec<(i64, DbNode)> = Vec::new();
        let mut column = 0i64;
        for child in nodes {
            if child.kind.as_str() == "docbook:colspec" {
                let number = child.props.get_str("docbook:colnum");
                column = number
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(column.saturating_add(1));
                let written = self.node(child, false);
                specs.extend(written.into_iter().map(|spec| (column, spec)));
            }
        }
        // Spans refer to columns by name.
        let spans = rows.iter().any(|(_, row)| {
            row.children.iter().any(|cell| {
                cell.props.get_int(prop::COLSPAN).unwrap_or(1) > 1
                    && !cell.props.contains("docbook:namest")
            })
        });
        let names = if spans {
            name_columns(&mut specs, column_count(nodes))
        } else {
            Vec::new()
        };
        let mut out: Vec<_> = specs.into_iter().map(|(_, spec)| spec).collect();
        if rows.iter().any(|(group, row)| {
            *group == RowGroup::Body
                && row
                    .children
                    .iter()
                    .any(|c| c.kind.as_str() == node::TABLE_HEADER)
        }) {
            self.lost
                .insert("the header role of cells in a table's body".to_string());
        }

        let mut groups: [Vec<DbNode>; 3] = Default::default();
        // For each column, how many more rows a cell above reaches into.
        let mut covered: Vec<i64> = Vec::new();
        for (group, row) in rows {
            let mut written = self.node(row, false);
            if spans && let Some(DbNode::Element { children, .. }) = written.first_mut() {
                name_spans(row, children, &names, &mut covered);
            }
            groups[group as usize].extend(written);
        }
        let [body, head, foot] = groups;
        for (name, rows, required) in [
            ("thead", head, false),
            ("tfoot", foot, false),
            ("tbody", body, true),
        ] {
            if required || !rows.is_empty() {
                out.push(element(name, rows));
            }
        }
        out
    }

    fn bibliography_entry(&mut self, node: &'a Node) -> DbNode {
        let props = &node.props;
        let mut children = Vec::new();
        if let Some(PropValue::Map(date)) = props.get(prop::DATE) {
            children.extend(format_date(date).map(|d| element("date", vec![text(d)])));
        }
        let role = |n: &Node| n.props.get_str(prop::FIELD_ROLE).map(str::to_string);
        let mut iter = node.children.iter().peekable();
        while let Some(child) = iter.next() {
            // The reader splits a page range in two.
            if role(child).as_deref() == Some("page_first")
                && let Some(last) = iter.next_if(|n| role(n).as_deref() == Some("page_last"))
            {
                let mut pages = self.inlines(&child.children);
                let separator = child.props.get_str("docbook:page-separator");
                pages.push(text(separator.unwrap_or("-")));
                pages.extend(self.inlines(&last.children));
                children.push(element("pagenums", pages));
            } else {
                children.extend(self.node(child, true));
            }
        }
        with_attrs(
            element(
                props.get_str("docbook:tag").unwrap_or("biblioentry"),
                children,
            ),
            &[("relation", props.get_str("docbook:biblioset-relation"))],
        )
    }

    fn bibliography_field(&mut self, node: &'a Node) -> DbNode {
        let props = &node.props;
        let name = props.get_str("docbook:tag").unwrap_or_else(|| {
            match props.get_str(prop::FIELD_ROLE).unwrap_or_default() {
                "author" => "author",
                "editor" => "editor",
                // DocBook nests a `<biblioset>` for the container. A flat
                // field can't say which fields belong to it.
                "title" | "container_title" => "title",
                "publisher" => "publishername",
                "publisher_location" => "address",
                "edition" => "edition",
                "volume" => "volumenum",
                "issue" => "issuenum",
                "page_first" | "page_last" => "pagenums",
                "identifier" => "biblioid",
                _ => "bibliomisc",
            }
        });
        let mut children = self.inlines(&node.children);
        if matches!(name, "author" | "editor") {
            // The reader leaves out `<personname>`. It holds the text and the
            // name's parts, but not what else is known about the person.
            let len = children
                .iter()
                .position(|n| {
                    !matches!(
                        n.name(),
                        None | Some(
                            "honorific"
                                | "firstname"
                                | "givenname"
                                | "othername"
                                | "surname"
                                | "lineage"
                        )
                    )
                })
                .unwrap_or(children.len());
            let rest = children.split_off(len);
            if !children.is_empty() {
                children = vec![element("personname", children)];
            }
            children.extend(rest);
        }
        let mut field = with_attrs(
            element(name, children),
            &[("class", props.get_str(prop::FIELD_SCHEME))],
        );
        self.common_attrs(node, &mut field);
        match name {
            "publishername" => element("publisher", vec![field]),
            "city" => element("address", vec![field]),
            _ => field,
        }
    }
}

fn close_section(open: &mut Vec<(i64, DbNode)>, out: &mut Vec<DbNode>) {
    let Some((_, section)) = open.pop() else {
        return;
    };
    match open.last_mut() {
        Some((_, DbNode::Element { children, .. })) => children.push(section),
        _ => out.push(section),
    }
}

/// Split a verbatim element's text at its `<co/>` markers.
fn verbatim(content: &str, markers: Option<&PropValue>) -> Vec<DbNode> {
    let mut entries: Vec<(usize, &HashMap<String, PropValue>)> = match markers {
        Some(PropValue::List(markers)) => markers
            .iter()
            .filter_map(|m| match m {
                PropValue::Map(map) => match map.get("offset") {
                    Some(PropValue::Int(i)) => Some((usize::try_from(*i).ok()?, map)),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    entries.sort_by_key(|(offset, _)| *offset);

    let mut out = Vec::new();
    let mut rest = content;
    let mut position = 0;
    for (offset, map) in entries {
        // Offsets count characters.
        let split = rest
            .char_indices()
            .nth(offset - position)
            .map_or(rest.len(), |(i, _)| i);
        let (before, after) = rest.split_at(split);
        if !before.is_empty() {
            out.push(text(before));
        }
        out.push(with_attrs(
            element("co", vec![]),
            &[
                ("xml:id", map_str(map, "id")),
                ("label", map_str(map, "label")),
            ],
        ));
        position = offset;
        rest = after;
    }
    if !rest.is_empty() {
        out.push(text(rest));
    }
    out
}

fn map_str<'m>(map: &'m HashMap<String, PropValue>, key: &str) -> Option<&'m str> {
    match map.get(key) {
        Some(PropValue::String(s)) => Some(s),
        _ => None,
    }
}

/// Write an `<areaspec>`, `<areaset>` or `<area>` from its map.
fn area(name: &str, map: &HashMap<String, PropValue>) -> DbNode {
    let mut children = Vec::new();
    if let Some(alt) = map_str(map, "alt") {
        children.push(element("alt", vec![text(alt)]));
    }
    if let Some(PropValue::List(areas)) = map.get("areas") {
        children.extend(areas.iter().filter_map(|entry| match entry {
            PropValue::Map(map) => Some(area(map_str(map, "kind").unwrap_or("area"), map)),
            _ => None,
        }));
    }
    with_attrs(
        element(name, children),
        &[
            ("xml:id", map_str(map, "id")),
            ("coords", map_str(map, "coords")),
            ("units", map_str(map, "units")),
            ("otherunits", map_str(map, "otherunits")),
            ("label", map_str(map, "label")),
        ],
    )
}

fn is_table_part(kind: &str) -> bool {
    matches!(
        kind,
        "docbook:colspec"
            | node::TABLE_ROW
            | node::TABLE_HEAD
            | node::TABLE_BODY
            | node::TABLE_FOOT
    )
}

#[derive(Clone, Copy, PartialEq)]
enum RowGroup {
    Body,
    Head,
    Foot,
}

/// Whether a table has header cells in its body, which only HTML's elements
/// can express.
fn needs_html(nodes: &[Node]) -> bool {
    let mut rows = Vec::new();
    table_rows(nodes, None, &mut rows);
    let mut in_body = false;
    let mut has_names = nodes.iter().any(|n| n.kind.as_str() == "docbook:colspec");
    for (group, row) in rows {
        for cell in &row.children {
            in_body |= group != RowGroup::Head && cell.kind.as_str() == node::TABLE_HEADER;
            has_names |= cell.props.contains("docbook:namest");
        }
    }
    in_body && !has_names
}

/// The rows of a table with their groups.
fn table_rows<'a>(nodes: &'a [Node], group: Option<RowGroup>, out: &mut Vec<(RowGroup, &'a Node)>) {
    for node in nodes {
        match node.kind.as_str() {
            node::TABLE_HEAD => table_rows(&node.children, Some(RowGroup::Head), out),
            node::TABLE_BODY => table_rows(&node.children, Some(RowGroup::Body), out),
            node::TABLE_FOOT => table_rows(&node.children, Some(RowGroup::Foot), out),
            node::TABLE_ROW => {
                let is_header = !node.children.is_empty()
                    && node
                        .children
                        .iter()
                        .all(|c| c.kind.as_str() == node::TABLE_HEADER)
                    && out.iter().all(|(g, _)| *g == RowGroup::Head);
                let row_group = match node.props.get_str("docbook:row-group") {
                    Some("thead") => RowGroup::Head,
                    Some("tfoot") => RowGroup::Foot,
                    _ => group.unwrap_or(if is_header {
                        RowGroup::Head
                    } else {
                        RowGroup::Body
                    }),
                };
                out.push((row_group, node));
            }
            _ => {}
        }
    }
}

fn span_of(cell: &Node, key: &str) -> i64 {
    cell.props.get_int(key).unwrap_or(1).clamp(1, 1000)
}

fn column_count(nodes: &[Node]) -> i64 {
    let mut rows = Vec::new();
    table_rows(nodes, None, &mut rows);
    let colspecs = nodes
        .iter()
        .filter(|n| n.kind.as_str() == "docbook:colspec")
        .count() as i64;
    let mut covered = Vec::new();
    let mut columns = colspecs.max(1);
    for (_, row) in rows {
        place_cells(row, &mut covered);
        columns = columns.max(covered.len() as i64);
    }
    columns
}

/// Find the first column, from 0, of each cell in a row, given how many more
/// rows the cells above reach into in each column. Updates that for the next
/// row.
fn place_cells(row: &Node, covered: &mut Vec<i64>) -> Vec<usize> {
    let mut starts = Vec::with_capacity(row.children.len());
    let mut taken = vec![0; covered.len()];
    let mut column = 0;
    for cell in &row.children {
        while covered.get(column).is_some_and(|n| *n > 0) {
            column += 1;
        }
        starts.push(column);
        let end = column + span_of(cell, prop::COLSPAN) as usize;
        if taken.len() < end {
            taken.resize(end, 0);
        }
        taken[column..end].fill(span_of(cell, prop::ROWSPAN));
        column = end;
    }
    covered.resize(taken.len(), 0);
    for (n, rowspan) in covered.iter_mut().zip(taken) {
        *n = (*n).max(rowspan).max(1) - 1;
    }
    starts
}

/// Give each column a `colspec` with a name, and return the names.
fn name_columns(specs: &mut Vec<(i64, DbNode)>, count: i64) -> Vec<String> {
    let taken: HashSet<String> = specs
        .iter()
        .filter_map(|(_, spec)| spec.get_attr("colname").map(str::to_string))
        .collect();
    let mut names = Vec::new();
    for column in 1..=count {
        let mut name = format!("c{column}");
        while taken.contains(&name) {
            name.push('_');
        }
        let known = specs.iter_mut().find(|(c, _)| *c == column);
        if let Some((_, spec)) = known {
            if let Some(existing) = spec.get_attr("colname") {
                name = existing.to_string();
            } else if let DbNode::Element { attrs, .. } = spec {
                set_attr(attrs, Attribute::new("colname", &*name));
            }
        } else {
            let mut attrs = vec![("colname", Some(name.as_str()))];
            let number = column.to_string();
            if !taken.is_empty() {
                attrs.push(("colnum", Some(&number)));
            }
            specs.push((column, with_attrs(element("colspec", vec![]), &attrs)));
        }
        names.push(name);
    }
    specs.sort_by_key(|(column, _)| *column);
    names
}

/// Set `namest` and `nameend` on the entries that span columns.
fn name_spans(row: &Node, entries: &mut [DbNode], names: &[String], covered: &mut Vec<i64>) {
    let starts = place_cells(row, covered);
    for ((cell, start), entry) in row.children.iter().zip(starts).zip(entries) {
        let span = span_of(cell, prop::COLSPAN) as usize;
        if span > 1
            && cell.props.get_str("docbook:namest").is_none()
            && let DbNode::Element { attrs, .. } = entry
            && let (Some(first), Some(last)) = (names.get(start), names.get(start + span - 1))
        {
            set_attr(attrs, Attribute::new("namest", first));
            set_attr(attrs, Attribute::new("nameend", last));
        }
    }
}

/// Format a date map as ISO 8601.
fn format_date(map: &HashMap<String, PropValue>) -> Option<String> {
    let part = |key: &str| match map.get(key) {
        Some(PropValue::Int(i)) => Some(*i),
        _ => None,
    };
    let year = part("year")?;
    Some(match (part("month"), part("day")) {
        (Some(month), Some(day)) => format!("{year:04}-{month:02}-{day:02}"),
        (Some(month), None) => format!("{year:04}-{month:02}"),
        _ => format!("{year:04}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_core::Properties;

    #[test]
    fn test_emit_empty() {
        let doc = Document {
            content: Node::new(node::DOCUMENT),
            resources: Default::default(),
            metadata: Properties::new(),
            source: None,
        };

        let result = emit(&doc).unwrap();
        let xml = String::from_utf8(result.value).unwrap();
        assert!(xml.contains("<article"));
        // An empty root element is emitted self-closing (`<article .../>`) —
        // valid XML equivalent to `<article ...></article>`.
        assert!(xml.contains("/>"));
    }

    #[test]
    fn test_emit_paragraph() {
        let doc = Document {
            content: Node::new(node::DOCUMENT).child(
                Node::new(node::PARAGRAPH)
                    .child(Node::new(node::TEXT).prop(prop::CONTENT, "Hello, world!")),
            ),
            resources: Default::default(),
            metadata: Properties::new(),
            source: None,
        };

        let result = emit(&doc).unwrap();
        let xml = String::from_utf8(result.value).unwrap();
        assert!(xml.contains("<para>Hello, world!</para>"));
    }

    #[test]
    fn test_emit_with_title() {
        let mut metadata = Properties::new();
        metadata.set("title", "Test Document".to_string());

        let doc = Document {
            content: Node::new(node::DOCUMENT),
            resources: Default::default(),
            metadata,
            source: None,
        };

        let result = emit(&doc).unwrap();
        let xml = String::from_utf8(result.value).unwrap();
        assert!(xml.contains("<title>Test Document</title>"));
    }

    #[test]
    fn test_roundtrip_through_reader() {
        let docbook = r#"<?xml version="1.0"?>
<article><title>T</title><para>Hello <emphasis>world</emphasis></para></article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(xml.contains("<para>Hello <emphasis>world</emphasis></para>"));
    }

    #[test]
    fn test_roundtrip_mathml_equation() {
        let docbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns="http://docbook.org/ns/docbook"><equation><title>T</title><mml:math xmlns:mml="http://www.w3.org/1998/Math/MathML"><mml:mi>x</mml:mi></mml:math></equation></article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(r#"<mml:math xmlns:mml="http://www.w3.org/1998/Math/MathML"><mml:mi>x</mml:mi></mml:math>"#),
            "emitted XML missing raw mml:math: {xml}"
        );
        assert!(
            xml.contains("<equation>"),
            "expected <equation> (has title): {xml}"
        );

        let reparsed = super::super::read::parse(&xml).unwrap();
        let formula = &reparsed.value.content.children[0].children[0];
        assert_eq!(formula.kind.as_str(), "math_display");
        assert_eq!(formula.props.get_str("math:format"), Some("mathml"));
        assert_eq!(
            formula.props.get_str("math:source"),
            parsed.value.content.children[0].children[0]
                .props
                .get_str("math:source")
        );
    }

    #[test]
    fn test_roundtrip_mathphrase() {
        let docbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns="http://docbook.org/ns/docbook"><informalequation><mathphrase>x<superscript>n</superscript></mathphrase></informalequation></article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains("<informalequation><mathphrase>x<superscript>n</superscript></mathphrase></informalequation>"),
            "unexpected emitted XML: {xml}"
        );
    }

    #[test]
    fn test_roundtrip_mathml_inlineequation() {
        let docbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns="http://docbook.org/ns/docbook"><para>x is <inlineequation><mml:math xmlns:mml="http://www.w3.org/1998/Math/MathML"><mml:mi>x</mml:mi></mml:math></inlineequation>.</para></article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(r#"<mml:math xmlns:mml="http://www.w3.org/1998/Math/MathML"><mml:mi>x</mml:mi></mml:math>"#),
            "emitted XML missing raw mml:math: {xml}"
        );

        let reparsed = super::super::read::parse(&xml).unwrap();
        let para = &reparsed.value.content.children[0].children[0];
        let formula = &para.children[1];
        assert_eq!(formula.kind.as_str(), "math_inline");
        assert_eq!(formula.props.get_str("math:format"), Some("mathml"));
    }

    #[test]
    fn test_roundtrip_multi_entry_variablelist() {
        let docbook = r#"<?xml version="1.0"?>
<article xmlns="http://docbook.org/ns/docbook">
  <variablelist>
    <varlistentry>
      <term>Term1</term>
      <listitem><para>Def1.</para></listitem>
    </varlistentry>
    <varlistentry>
      <term>Term2</term>
      <listitem><para>Def2.</para></listitem>
    </varlistentry>
  </variablelist>
</article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(
                "<variablelist><varlistentry><term>Term1</term><listitem><para>Def1.</para></listitem></varlistentry><varlistentry><term>Term2</term><listitem><para>Def2.</para></listitem></varlistentry></variablelist>"
            ),
            "entries bled together or were dropped: {xml}"
        );
        let reparsed = super::super::read::parse(&xml).unwrap();
        assert_eq!(parsed.value.content, reparsed.value.content);
    }

    #[test]
    fn test_roundtrip_variablelist_multiple_terms_one_desc() {
        let docbook = r#"<?xml version="1.0"?>
<article xmlns="http://docbook.org/ns/docbook">
  <variablelist>
    <varlistentry>
      <term>TermA</term>
      <term>TermB</term>
      <listitem><para>Shared definition.</para></listitem>
    </varlistentry>
  </variablelist>
</article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(
                "<variablelist><varlistentry><term>TermA</term><term>TermB</term><listitem><para>Shared definition.</para></listitem></varlistentry></variablelist>"
            ),
            "unexpected emitted XML: {xml}"
        );
        let reparsed = super::super::read::parse(&xml).unwrap();
        assert_eq!(parsed.value.content, reparsed.value.content);
    }

    #[test]
    fn test_roundtrip_qandaset_multi_entry() {
        let docbook = r#"<?xml version="1.0"?>
<article xmlns="http://docbook.org/ns/docbook">
  <qandaset defaultlabel="qanda">
    <qandaentry>
      <question><para>Q1?</para></question>
      <answer><para>A1.</para></answer>
      <answer><para>A1b.</para></answer>
    </qandaentry>
    <qandaentry>
      <question><para>Q2, unanswered?</para></question>
    </qandaentry>
  </qandaset>
</article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(r#"<qandaset defaultlabel="qanda">"#),
            "defaultlabel dropped: {xml}"
        );
        assert!(
            xml.contains(
                "<qandaentry><question><para>Q1?</para></question><answer><para>A1.</para></answer><answer><para>A1b.</para></answer></qandaentry>"
            ),
            "multi-answer entry corrupted: {xml}"
        );
        assert!(
            xml.contains(
                "<qandaentry><question><para>Q2, unanswered?</para></question></qandaentry>"
            ),
            "unanswered question not preserved: {xml}"
        );
        let reparsed = super::super::read::parse(&xml).unwrap();
        assert_eq!(parsed.value.content, reparsed.value.content);
    }

    #[test]
    fn test_roundtrip_qandaset_nested_qandadiv() {
        let docbook = r#"<?xml version="1.0"?>
<article xmlns="http://docbook.org/ns/docbook">
  <qandaset>
    <qandadiv>
      <title>Section One</title>
      <qandaentry>
        <question><para>Q1?</para></question>
        <answer><para>A1.</para></answer>
      </qandaentry>
    </qandadiv>
    <qandadiv>
      <title>Section Two</title>
      <qandaentry>
        <question><para>Q2?</para></question>
        <answer><para>A2.</para></answer>
      </qandaentry>
    </qandadiv>
  </qandaset>
</article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();
        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(
                "<qandaset><qandadiv><title>Section One</title><qandaentry><question><para>Q1?</para></question><answer><para>A1.</para></answer></qandaentry></qandadiv><qandadiv><title>Section Two</title><qandaentry><question><para>Q2?</para></question><answer><para>A2.</para></answer></qandaentry></qandadiv></qandaset>"
            ),
            "unexpected emitted XML: {xml}"
        );
        let reparsed = super::super::read::parse(&xml).unwrap();
        assert_eq!(parsed.value.content, reparsed.value.content);
    }

    #[test]
    fn test_roundtrip_inline_co_markers() {
        let docbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns="http://docbook.org/ns/docbook"><example><programlisting>a<co xml:id="co.1"/>b<co xml:id="co.2" label="2"/>c</programlisting><calloutlist><callout arearefs="co.1"><para>one</para></callout><callout arearefs="co.2"><para>two</para></callout></calloutlist></example></article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();

        let example = &parsed.value.content.children[0].children[0];
        let code_block = &example.children[0];
        assert_eq!(code_block.kind.as_str(), node::CODE_BLOCK);
        assert_eq!(code_block.props.get_str(prop::CONTENT), Some("abc"));
        let markers = match code_block.props.get("docbook:callout-markers") {
            Some(PropValue::List(m)) => m,
            other => panic!("expected callout-markers list, got {other:?}"),
        };
        assert_eq!(markers.len(), 2);
        let PropValue::Map(m0) = &markers[0] else {
            panic!("marker 0 not a map")
        };
        assert_eq!(m0.get("id"), Some(&PropValue::String("co.1".to_string())));
        assert_eq!(m0.get("offset"), Some(&PropValue::Int(1)));
        let PropValue::Map(m1) = &markers[1] else {
            panic!("marker 1 not a map")
        };
        assert_eq!(m1.get("id"), Some(&PropValue::String("co.2".to_string())));
        assert_eq!(m1.get("offset"), Some(&PropValue::Int(2)));
        assert_eq!(m1.get("label"), Some(&PropValue::String("2".to_string())));

        let calloutlist = &example.children[1];
        assert_eq!(calloutlist.kind.as_str(), node::LIST);
        assert_eq!(
            calloutlist.props.get_str("docbook:tag"),
            Some("calloutlist")
        );
        let callout0 = &calloutlist.children[0];
        assert_eq!(callout0.kind.as_str(), node::LIST_ITEM);
        assert_eq!(callout0.props.get_str("docbook:tag"), Some("callout"));
        assert_eq!(callout0.props.get_str("docbook:arearefs"), Some("co.1"));

        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(
                r#"<programlisting>a<co xml:id="co.1"/>b<co xml:id="co.2" label="2"/>c</programlisting>"#
            ),
            "unexpected emitted programlisting: {xml}"
        );
        assert!(
            xml.contains(
                r#"<calloutlist><callout arearefs="co.1"><para>one</para></callout><callout arearefs="co.2"><para>two</para></callout></calloutlist>"#
            ),
            "unexpected emitted calloutlist: {xml}"
        );

        let reparsed = super::super::read::parse(&xml).unwrap();
        assert_eq!(parsed.value.content, reparsed.value.content);
    }

    #[test]
    fn test_roundtrip_areaspec_external_coordinates() {
        let docbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<article xmlns="http://docbook.org/ns/docbook"><example><programlistingco><areaspec units="linecolumn"><area xml:id="area.1" coords="1 1"/><area xml:id="area.2" coords="2 1" label="2"/></areaspec><programlisting>fn main() {
    print();
}</programlisting></programlistingco><calloutlist><callout arearefs="area.1"><para>Function definition.</para></callout><callout arearefs="area.2"><para>The call.</para></callout></calloutlist></example></article>"#;
        let parsed = super::super::read::parse(docbook).unwrap();

        let example = &parsed.value.content.children[0].children[0];
        let wrapper = &example.children[0];
        assert_eq!(wrapper.kind.as_str(), node::DIV);
        assert_eq!(
            wrapper.props.get_str("docbook:tag"),
            Some("programlistingco")
        );
        let code_block = &wrapper.children[0];
        assert_eq!(code_block.kind.as_str(), node::CODE_BLOCK);
        assert!(
            code_block
                .props
                .get_str(prop::CONTENT)
                .unwrap()
                .contains("fn main")
        );
        let areaspec = match code_block.props.get("docbook:areaspec") {
            Some(PropValue::Map(m)) => m,
            other => panic!("expected areaspec map, got {other:?}"),
        };
        assert_eq!(
            areaspec.get("units"),
            Some(&PropValue::String("linecolumn".to_string()))
        );
        let areas = match areaspec.get("areas") {
            Some(PropValue::List(a)) => a,
            other => panic!("expected areas list, got {other:?}"),
        };
        assert_eq!(areas.len(), 2);
        let PropValue::Map(a0) = &areas[0] else {
            panic!("area 0 not a map")
        };
        assert_eq!(a0.get("id"), Some(&PropValue::String("area.1".to_string())));
        assert_eq!(
            a0.get("coords"),
            Some(&PropValue::String("1 1".to_string()))
        );
        let PropValue::Map(a1) = &areas[1] else {
            panic!("area 1 not a map")
        };
        assert_eq!(a1.get("label"), Some(&PropValue::String("2".to_string())));

        let emitted = emit(&parsed.value).unwrap();
        let xml = String::from_utf8(emitted.value).unwrap();
        assert!(
            xml.contains(r#"<areaspec units="linecolumn"><area xml:id="area.1" coords="1 1"/><area xml:id="area.2" coords="2 1" label="2"/></areaspec>"#),
            "unexpected emitted areaspec: {xml}"
        );

        let reparsed = super::super::read::parse(&xml).unwrap();
        assert_eq!(parsed.value.content, reparsed.value.content);
    }

    /// Read, write and read again: the XML written and the first document.
    fn rewrite(docbook: &str) -> (String, Document) {
        let first = super::super::read::parse(docbook).unwrap().value;
        let xml = String::from_utf8(emit(&first).unwrap().value).unwrap();
        let again = super::super::read::parse(&xml).unwrap().value;
        assert_eq!(first.content, again.content, "{xml}");
        assert_eq!(first.metadata, again.metadata, "{xml}");
        (xml, first)
    }

    #[test]
    fn keeps_what_the_ir_has_no_place_for() {
        for part in [
            // Attributes of elements that have no node of their own.
            r#"<table><title role="t">T</title><tgroup cols="1"><tbody><row><entry>x</entry></row></tbody></tgroup></table>"#,
            r#"<informaltable><tgroup cols="1" align="left"><thead valign="top"><row><entry>x</entry></row></thead><tbody><row><entry>y</entry></row></tbody></tgroup></informaltable>"#,
            r#"<variablelist><varlistentry xml:id="v"><term>a</term><listitem><para>b</para></listitem></varlistentry></variablelist>"#,
            r#"<mediaobject xml:id="m" role="r"><imageobject><imagedata xml:id="i" fileref="a.png"/></imageobject></mediaobject>"#,
            r#"<mediaobject><imageobject role="html"><imagedata fileref="a.png"/></imageobject></mediaobject>"#,
            r#"<mediaobject><imageobject><imagedata fileref="a.png"/></imageobject><textobject><phrase role="r">a <emphasis>b</emphasis></phrase></textobject></mediaobject>"#,
            r#"<mediaobject><imageobject><imagedata entityref="e"/></imageobject></mediaobject>"#,
            // Markup in elements whose node has only text.
            "<screen>$ <userinput>ls</userinput>\nx</screen>",
            r#"<programlisting>a<co xml:id="c" linkends="d"/>b</programlisting>"#,
            r#"<para><userinput>a<co xml:id="c"/></userinput></para>"#,
            "<address><street>1 Main St</street>\n<city>Town</city></address>",
            // Comments between nodes that each have a role.
            "<itemizedlist><!-- c --><listitem><para>x</para></listitem></itemizedlist>",
            "<informaltable><tgroup cols=\"1\"><!-- c --><tbody><row><?p i?><entry>x</entry></row></tbody></tgroup></informaltable>",
            "<informaltable><tgroup cols=\"1\"><tbody><row><entry>x</entry></row></tbody></tgroup><tgroup cols=\"2\"><tbody><row><entry>y</entry><entry>z</entry></row></tbody></tgroup></informaltable>",
            r#"<programlistingco><areaspec role="r"><area xml:id="a" coords="1" linkends="c"/></areaspec><programlisting>x</programlisting></programlistingco>"#,
            // Citations.
            "<bibliolist><biblioentry><authorgroup><author><personname>A</personname></author><author><personname>B</personname></author></authorgroup><publisher><publishername>P</publishername><address>Q</address></publisher></biblioentry></bibliolist>",
            "<bibliolist><biblioentry><pagenums>10\u{2013}20</pagenums></biblioentry></bibliolist>",
            // References that can't be resolved.
            r#"<para><link xlink:href="&base;/x" xml:id="&id;">x</link></para>"#,
        ] {
            let docbook = format!(
                r#"<article xmlns="{DOCBOOK_NS}" xmlns:xlink="{XLINK_NS}">{part}</article>"#
            );
            let (xml, _) = rewrite(&docbook);
            assert!(xml.contains(part), "{part}\nbecame {xml}");
        }
    }

    #[test]
    fn keeps_the_attributes_and_comments_of_info() {
        let (xml, doc) = rewrite(
            r#"<article><info xml:id="i"><title role="t">T</title><!-- c --></info><para>x</para></article>"#,
        );
        assert!(
            xml.contains(r#"<info xml:id="i"><title role="t">T</title><!-- c --></info>"#),
            "{xml}"
        );
        assert_eq!(doc.metadata.get_str("title"), Some("T"));
    }

    #[test]
    fn html_tables() {
        let table = r#"<informaltable><tr><th>a</th><td colspan="2">b</td></tr><tr><td rowspan="2">c</td><td>d</td><td>e</td></tr></informaltable>"#;
        let (xml, doc) = rewrite(&format!("<article>{table}</article>"));
        assert!(xml.contains(table), "{xml}");
        let row = &doc.content.children[0].children[0].children[0];
        assert_eq!(row.children[0].kind.as_str(), node::TABLE_HEADER);
        assert_eq!(row.children[1].props.get_int(prop::COLSPAN), Some(2));
    }

    #[test]
    fn column_spans_with_unnamed_columns() {
        let cell = |span: i64| Node::new(node::TABLE_CELL).prop(prop::COLSPAN, span);
        let table = Node::new(node::TABLE)
            .child(Node::new("docbook:colspec").prop("docbook:colname", "first"))
            .child(Node::new(node::TABLE_ROW).child(cell(1)).child(cell(2)));
        let doc = Document {
            content: Node::new(node::DOCUMENT).child(table),
            resources: Default::default(),
            metadata: Properties::new(),
            source: None,
        };
        let xml = String::from_utf8(emit(&doc).unwrap().value).unwrap();
        assert!(
            xml.contains(concat!(
                r#"<colspec colname="first"/><colspec colname="c2" colnum="2"/>"#,
                r#"<colspec colname="c3" colnum="3"/>"#
            )),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<entry namest="c2" nameend="c3"/>"#),
            "{xml}"
        );
    }

    #[test]
    fn footnotes_stay_where_they_are() {
        let para = r#"<para>a<footnote xml:id="f"><para>n</para></footnote> b<footnoteref linkend="f"/></para>"#;
        let (xml, doc) = rewrite(&format!("<article>{para}</article>"));
        assert!(xml.contains(para), "{xml}");
        let note = &doc.content.children[0].children[0].children[1];
        assert_eq!(note.props.get_str(prop::LABEL), Some("f"));
    }

    #[test]
    fn ids_are_xml_names() {
        let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s);
        let doc = Document {
            content: Node::new(node::DOCUMENT)
                .child(
                    Node::new(node::PARAGRAPH)
                        .prop(prop::ID, "1-intro")
                        .child(text("x")),
                )
                .child(
                    Node::new(node::PARAGRAPH).child(
                        Node::new(node::LINK)
                            .prop(prop::URL, "#1-intro")
                            .child(text("y")),
                    ),
                ),
            resources: Default::default(),
            metadata: Properties::new(),
            source: None,
        };
        let result = emit(&doc).unwrap();
        let xml = String::from_utf8(result.value).unwrap();
        assert!(xml.contains(r#"xml:id="id-1-intro""#), "{xml}");
        assert!(xml.contains(r##"xlink:href="#id-1-intro""##), "{xml}");
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn characters_xml_forbids_are_reported() {
        let doc = Document {
            content: Node::new(node::DOCUMENT).child(
                Node::new(node::PARAGRAPH)
                    .child(Node::new(node::TEXT).prop(prop::CONTENT, "a\u{1}")),
            ),
            resources: Default::default(),
            metadata: Properties::new(),
            source: None,
        };
        assert_eq!(emit(&doc).unwrap().warnings.len(), 1);
    }

    #[test]
    fn the_docbook_4_dtd_is_not_claimed() {
        let dtd = r#"PUBLIC "-//OASIS//DTD DocBook XML V4.5//EN" "http://www.oasis-open.org/docbook/xml/4.5/docbookx.dtd""#;
        let emitted = |docbook: &str| {
            let doc = super::super::read::parse(docbook).unwrap().value;
            let result = emit(&doc).unwrap();
            (
                String::from_utf8(result.value).unwrap(),
                result.warnings.len(),
            )
        };
        let (xml, warnings) = emitted(&format!("<!DOCTYPE article {dtd}><article/>"));
        assert!(!xml.contains("DOCTYPE"), "{xml}");
        assert_eq!(warnings, 1);
        let (xml, _) = emitted(&format!(
            "<!DOCTYPE article {dtd} [<!ENTITY e 'x'>]><article/>"
        ));
        assert!(
            xml.contains("<!DOCTYPE article [<!ENTITY e 'x'>]>"),
            "{xml}"
        );
    }
}
