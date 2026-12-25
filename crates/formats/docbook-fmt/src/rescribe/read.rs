//! DocBook → rescribe reader.
//!
//! Translates `crate::DocBookDoc` into rescribe's document IR. Supports
//! DocBook 5 and DocBook 4 elements.
//!
//! ```
//! use docbook_fmt::rescribe::parse;
//!
//! let docbook = r#"<?xml version="1.0"?>
//! <article xmlns="http://docbook.org/ns/docbook">
//!   <title>Example Article</title>
//!   <para>Hello, world!</para>
//! </article>"#;
//!
//! let result = parse(docbook).unwrap();
//! let doc = result.value;
//! ```

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::ast::{Visit, walk};
use crate::{Attribute, Diagnostic, DocBookDoc, Node as DbNode};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, PropValue, Properties, Severity,
    WarningKind,
};
use rescribe_format_api::Parse as _;
use rescribe_std::{node, prop};

pub(super) const DOCBOOK_NS: &str = "http://docbook.org/ns/docbook";
pub(super) const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
/// Prefix of the properties that hold attributes with no property of their
/// own, followed by the attribute's name.
pub(super) const ATTR_PREFIX: &str = "docbook:attr:";

/// Property with the source of the attributes whose value has an unresolved
/// entity reference, by value.
pub(super) const ATTR_SOURCES: &str = "docbook:attr-sources";
/// Prefix of the metadata that holds the attributes of the document's
/// `<info>`.
pub(super) const INFO_ATTR_PREFIX: &str = "docbook:info-attr:";
/// Metadata with what the document's `<info>` holds besides elements, as XML.
pub(super) const INFO_EXTRA: &str = "docbook:info-extra";

/// Elements nested deeper than this are kept as raw XML: this module, and
/// every consumer of the IR, recurses over the tree.
const MAX_DEPTH: usize = 256;

/// Parse DocBook XML into a document. The text is decoded already, so an
/// encoding named in its XML declaration has no effect.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = crate::parse_str(input);
    Ok(to_document(&doc, diagnostics))
}

/// Parse DocBook XML in the encoding that its byte order mark or its XML
/// declaration tells.
pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = DocBookDoc::parse(input);
    Ok(to_document(&doc, diagnostics))
}

fn to_document(doc: &DocBookDoc, diagnostics: Vec<Diagnostic>) -> ConversionResult<Document> {
    let mut reader = Reader {
        prefix: docbook_prefix(doc),
        noted: HashSet::new(),
        metadata: Properties::new(),
        warnings: diagnostics
            .into_iter()
            .map(|d| {
                FidelityWarning::new(
                    Severity::Major,
                    WarningKind::FeatureLost("xml-parse-error".to_string()),
                    format!("DocBook XML parse error: {}", d.message),
                )
            })
            .collect(),
        lossy: false,
    };
    walk(&doc.nodes, |visit| {
        if let Visit::Enter(node) = visit
            && node.name().map(|n| reader.local_name(n)) == Some("footnoteref")
            && let Some(id) = node.get_attr("linkend")
        {
            reader.noted.insert(id.to_string());
        }
    });
    if let Some(standalone) = doc.xml_decl.as_ref().and_then(|d| d.standalone.as_ref()) {
        reader
            .metadata
            .set("docbook:standalone", standalone.clone());
    }

    let is_element = |n: &DbNode| n.name().is_some();
    let first = doc.nodes.iter().position(is_element);
    let last = doc.nodes.iter().rposition(is_element);
    let content = match (first, last) {
        (Some(first), Some(last)) => {
            reader.keep_outside("docbook:prolog", &doc.nodes[..first]);
            reader.keep_outside("docbook:epilog", &doc.nodes[last + 1..]);
            let content = reader.children(&doc.nodes[first..=last], Scope::default());
            // Other root elements have a node that says which they are.
            if let ([only], Some(root)) = (content.as_slice(), doc.root())
                && !matches!(only.kind.as_str(), node::DIV | node::BIBLIOGRAPHY)
                && let Some(name) = root.name()
            {
                let name = reader.local_name(name).to_string();
                reader.metadata.set("docbook:root", name);
            }
            content
        }
        _ => reader.children(&doc.nodes, Scope::default()),
    };

    let document = Document {
        content: Node::new(node::DOCUMENT).children(content),
        resources: Default::default(),
        metadata: reader.metadata,
        source: None,
    };
    ConversionResult::with_warnings(document, reader.warnings)
}

/// The prefix, with its colon, that the root element binds to the DocBook
/// namespace.
fn docbook_prefix(doc: &DocBookDoc) -> Option<String> {
    doc.root()?.attrs()?.iter().find_map(|a| {
        let prefix = a.name.strip_prefix("xmlns:")?;
        (a.value == DOCBOOK_NS).then(|| format!("{prefix}:"))
    })
}

/// Where a run of sibling nodes is.
#[derive(Clone, Copy, Default)]
struct Scope<'a> {
    /// The element they are in, or "" outside the root element.
    parent: &'a str,
    /// They are front matter: `parent` is the document's `<info>`.
    header: bool,
    /// They are the fields of a citation, for [`convert_biblio_field`].
    fields: bool,
    /// They are somewhere inside a citation's field.
    in_field: bool,
    /// `thead`, `tbody` or `tfoot`, inside one.
    row_group: Option<&'static str>,
    /// Number of sections around them.
    sections: i64,
    /// Number of elements around them.
    depth: usize,
    /// The prefix for XLink attributes, if it isn't `xlink`.
    xlink: Option<&'a str>,
}

struct Reader {
    prefix: Option<String>,
    /// Ids of the footnotes that a `<footnoteref>` refers to.
    noted: HashSet<String>,
    metadata: Properties,
    warnings: Vec<FidelityWarning>,
    /// Something inside the current element has no place in the nodes made so
    /// far. The innermost element that has a node of its own then keeps its
    /// source, which the writer puts back.
    lossy: bool,
}

impl Reader {
    fn warn(&mut self, feature: &str, message: String) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost(feature.to_string()),
            message,
        ));
    }

    /// Store what is outside the root element, such as the DOCTYPE, as XML.
    fn keep_outside(&mut self, key: &str, nodes: &[DbNode]) {
        let is_blank =
            |n: &DbNode| matches!(n, DbNode::Text { content, .. } if content.trim().is_empty());
        if !nodes.iter().all(is_blank) {
            self.metadata.set(key, raw_xml(nodes));
        }
    }

    fn children(&mut self, nodes: &[DbNode], scope: Scope<'_>) -> Vec<Node> {
        let mut out = Vec::new();
        for (i, child) in nodes.iter().enumerate() {
            match child {
                DbNode::Element {
                    name,
                    attrs,
                    children,
                    ..
                } => self.element(child, name, attrs, children, scope, &mut out),
                DbNode::Text { content, .. } => {
                    let before = i.checked_sub(1).and_then(|i| nodes.get(i));
                    if !content.trim().is_empty()
                        || self.keeps_space(scope.parent, before, nodes.get(i + 1))
                    {
                        push_text(&mut out, content);
                    }
                }
                DbNode::Cdata { content, .. } => push_text(&mut out, content),
                DbNode::EntityRef {
                    expansion: Some(text),
                    ..
                } if !text.contains(['<', '&']) => push_text(&mut out, text),
                DbNode::EntityRef { name, .. } => match child.expansion_nodes() {
                    Some(nodes) => {
                        let scope = Scope {
                            depth: scope.depth + 1,
                            ..scope
                        };
                        for node in self.children(&nodes, scope) {
                            match node.props.get_str(prop::CONTENT) {
                                Some(text) if node.kind.as_str() == node::TEXT => {
                                    push_text(&mut out, text);
                                }
                                _ => out.push(node),
                            }
                        }
                    }
                    None => out.push(
                        raw(node::RAW_INLINE, format!("&{name};"))
                            .prop("docbook:entity", name.clone()),
                    ),
                },
                DbNode::Comment { .. }
                | DbNode::ProcessingInstruction { .. }
                | DbNode::Doctype { .. } => {
                    if holds_flow(scope) || scope.header {
                        let kind = if is_element_only(scope.parent) {
                            node::RAW_BLOCK
                        } else {
                            node::RAW_INLINE
                        };
                        out.push(raw(kind, raw_xml(std::slice::from_ref(child))));
                    } else {
                        self.lossy = true;
                    }
                }
                DbNode::Raw { content, .. } => {
                    out.push(raw(node::RAW_INLINE, content.clone()));
                }
            }
        }
        out
    }

    fn element(
        &mut self,
        source: &DbNode,
        name: &str,
        attrs: &[Attribute],
        kids: &[DbNode],
        scope: Scope<'_>,
        out: &mut Vec<Node>,
    ) {
        let name = self.local_name(name).to_string();
        let name = name.as_str();
        if scope.depth >= MAX_DEPTH {
            self.warn(
                "nesting-depth",
                format!("<{name}> is nested too deeply; kept as raw XML"),
            );
            out.push(raw(node::RAW_BLOCK, raw_xml(std::slice::from_ref(source))));
            return;
        }
        let xlink = attrs
            .iter()
            .find_map(|a| {
                let prefix = a.name.strip_prefix("xmlns:")?;
                (a.value == XLINK_NS).then_some(prefix)
            })
            .or(scope.xlink)
            .filter(|prefix| *prefix != "xlink");
        let attrs = &*match xlink {
            Some(prefix) => Cow::Owned(rename_xlink(attrs, prefix)),
            None => Cow::Borrowed(attrs),
        };
        // The content model of the equation elements is `mediaobject+`,
        // `mathphrase+` or MathML. MathML has no node kinds of its own here,
        // so its source goes to `split_mathml` by way of a marker span.
        if matches!(
            scope.parent,
            "equation" | "informalequation" | "inlineequation"
        ) && is_mathml_root(name)
        {
            out.push(
                Node::new(node::SPAN)
                    .prop("docbook:tag", "mathml-raw")
                    .prop(prop::CONTENT, raw_xml(std::slice::from_ref(source))),
            );
            return;
        }

        let is_document_info = is_info(name) && scope.depth == 1;
        let inner = Scope {
            parent: name,
            header: is_document_info,
            // A field's own children are inline content, not more fields,
            // unless the field only groups others.
            fields: if scope.fields {
                is_biblio_field_wrapper(name)
            } else {
                is_biblio_container(name)
            },
            in_field: scope.in_field || (scope.fields && !is_biblio_field_wrapper(name)),
            row_group: match name {
                "thead" => Some("thead"),
                "tfoot" => Some("tfoot"),
                "tbody" => Some("tbody"),
                "table" | "informaltable" | "entrytbl" => None,
                _ => scope.row_group,
            },
            sections: match name {
                "section" | "simplesect" => scope.sections + 1,
                "refsection" => scope.sections + 1,
                "sect1" | "refsect1" => 1,
                "sect2" | "refsect2" => 2,
                "sect3" | "refsect3" => 3,
                "sect4" => 4,
                "sect5" => 5,
                _ => scope.sections,
            },
            depth: scope.depth + 1,
            xlink,
        };
        let lossy_before = std::mem::take(&mut self.lossy);
        let mut children = self.children(kids, inner);
        separate_name_parts(&mut children);
        if matches!(name, "tgroup" | "entrytbl") {
            resolve_column_names(&mut children);
        }
        let mut lossy =
            std::mem::take(&mut self.lossy) || self.loses(name, attrs, kids, &children, scope);

        if scope.fields {
            let mut fields = convert_biblio_field(name, attrs, children);
            if fields.len() == 1
                && let Some(field) = fields.pop()
            {
                let mut field = attach_generic_attrs(field, name, attrs);
                if lossy && is_biblio_container(name) {
                    field = field.prop("docbook:raw", raw_xml(std::slice::from_ref(source)));
                    lossy = false;
                }
                fields.push(field);
            } else {
                lossy |= !attrs.is_empty();
            }
            out.extend(fields);
        } else if is_document_info {
            for attr in attrs {
                self.metadata.set(
                    format!("{INFO_ATTR_PREFIX}{}", attr.name),
                    attr.value.clone(),
                );
            }
            extract_metadata(&children, &mut self.metadata);
            lossy = false;
        } else if is_info(name) {
            self.inner_info(source, children, scope, out);
            lossy = false;
        } else if is_transparent(name) || (name == "personname" && scope.in_field) {
            // The writer computes `cols`.
            lossy |= attrs.iter().any(|a| a.name != "cols");
            out.extend(children);
        } else {
            let is_html_table = matches!(name, "table" | "informaltable")
                && children.iter().any(|c| c.kind.as_str() == node::TABLE_ROW)
                && !kids
                    .iter()
                    .any(|n| n.name().is_some_and(|n| self.local_name(n) == "tgroup"));
            let is_complex_media =
                matches!(name, "mediaobject" | "inlinemediaobject") && !self.is_simple_media(kids);
            let mut node = if is_complex_media {
                let node = if name == "mediaobject" {
                    generic_div(name, children)
                } else {
                    generic_span(name, children)
                };
                attach_generic_attrs(node, name, attrs)
            } else {
                convert_element(name, attrs, children, scope)
            };
            if scope.header {
                node = node.prop("docbook:field", name);
            }
            if is_html_table {
                node = node.prop("docbook:table-model", "html");
            }
            if name == "footnote"
                && let Some(id) = get_id(attrs)
                && self.noted.contains(id)
            {
                node = node.prop(prop::LABEL, id.to_string());
            }
            // The image and its alternative make one IMAGE node. Anything
            // else keeps its source, for the wrappers that have no node.
            // `extract_metadata` turns front matter into metadata. Fields
            // that it can't represent keep their source.
            let is_complex_field = scope.header
                && (name != "title" || !attrs.is_empty() || node.children.iter().any(is_markup));
            // The node of an area is only a carrier for the listing's.
            let is_carrier = matches!(name, "area" | "areaset" | "areaspec");
            if is_complex_media || is_complex_field || (lossy && !is_carrier) {
                node = node.prop("docbook:raw", raw_xml(std::slice::from_ref(source)));
                lossy = false;
            }
            out.push(node);
        }
        self.lossy = lossy_before || lossy;
    }

    /// Whether the node that an element is converted to leaves out something
    /// of its attributes or children.
    fn loses(
        &self,
        name: &str,
        attrs: &[Attribute],
        kids: &[DbNode],
        children: &[Node],
        scope: Scope<'_>,
    ) -> bool {
        let count = |wanted: &str| {
            kids.iter()
                .filter(|n| n.name().is_some_and(|n| self.local_name(n) == wanted))
                .count()
        };
        if scope.fields {
            // The writer puts one name in a `<publisher>` of its own, and one
            // city in an `<address>`.
            let only = |wanted: &str| children.len() == 1 && count(wanted) == 1;
            return match name {
                "authorgroup" => true,
                "publisher" => !only("publishername"),
                "address" => !only("city") && kids.iter().any(|n| n.name().is_some()),
                _ => false,
            };
        }
        // The phrase of an `alt` or `textobject`, if it has only text.
        let is_plain_text = |n: &Node| n.props.len() <= 1 && !n.children.iter().any(is_markup);
        match name {
            "table" | "informaltable" => count("tgroup") > 1 || count("tbody") > 1,
            "mediaobject" | "inlinemediaobject" if self.is_simple_media(kids) => {
                !attrs.is_empty()
                    || children
                        .iter()
                        .any(|c| c.kind.as_str() != node::IMAGE && !is_plain_text(c))
            }
            "area" | "areaset" | "areaspec" => {
                attrs
                    .iter()
                    .any(|a| a.unresolved || a.name == "role" || !is_modeled_attr(name, a))
                    || children.iter().any(|c| match name {
                        "area" => !is_plain_text(c),
                        _ => !c.props.contains("docbook:area"),
                    })
            }
            "programlistingco" => {
                children.iter().any(|c| c.props.contains("docbook:areas"))
                    && !children.iter().any(|c| c.kind.as_str() == node::CODE_BLOCK)
            }
            _ if is_verbatim(name) => children.iter().any(|c| is_markup(c) && !is_marker(c)),
            _ if flattens_content(name) => children.iter().any(is_markup),
            _ => false,
        }
    }

    /// The `<info>` of a section or other division. Its title is a heading
    /// like that of a division without `<info>`; the rest is kept as XML.
    fn inner_info(
        &mut self,
        source: &DbNode,
        children: Vec<Node>,
        scope: Scope<'_>,
        out: &mut Vec<Node>,
    ) {
        for mut title in children {
            if title.kind.as_str() != node::HEADING {
                continue;
            }
            // `scope` has the element that the `<info>` is about.
            if heading_level(scope).is_none() {
                title.kind = node::CAPTION.into();
                title.props.remove(prop::LEVEL);
            }
            out.push(title);
        }
        let mut rest = source.clone();
        if let DbNode::Element {
            attrs, children, ..
        } = &mut rest
        {
            children.retain(|n| n.name().is_none_or(|n| self.local_name(n) != "title"));
            if attrs.is_empty() && children.iter().all(|n| matches!(n, DbNode::Text { .. })) {
                return;
            }
        }
        out.push(raw(node::RAW_BLOCK, raw_xml(&[rest])));
    }

    /// Whether an IMAGE node can represent this media object's children: one
    /// image, and optionally a phrase as its text alternative.
    fn is_simple_media(&self, kids: &[DbNode]) -> bool {
        let mut images = 0;
        let mut texts = 0;
        for kid in kids {
            let only_child = |wanted: &str| {
                let mut names = kid
                    .children()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(DbNode::name);
                names.next().is_some_and(|n| self.local_name(n) == wanted) && names.next().is_none()
            };
            match kid.name().map(|n| self.local_name(n)) {
                None => {}
                Some("imageobject")
                    if only_child("imagedata")
                        && kid
                            .children()
                            .is_some_and(|c| c.iter().any(|n| n.get_attr("fileref").is_some())) =>
                {
                    images += 1;
                }
                Some("textobject") if only_child("phrase") => texts += 1,
                _ => return false,
            }
        }
        images == 1 && texts <= 1
    }

    fn local_name<'n>(&self, name: &'n str) -> &'n str {
        self.prefix
            .as_deref()
            .and_then(|prefix| name.strip_prefix(prefix))
            .unwrap_or(name)
    }

    /// Whether whitespace in `parent` between two nodes separates words, as
    /// opposed to being indentation.
    fn keeps_space(&self, parent: &str, before: Option<&DbNode>, after: Option<&DbNode>) -> bool {
        let is_inline = |n: Option<&DbNode>| match n {
            Some(DbNode::Element { name, .. }) => !is_block_element(self.local_name(name)),
            Some(_) => true,
            None => false,
        };
        if is_element_only(parent) {
            false
        } else if (is_block_element(parent) && !is_verbatim(parent))
            || matches!(
                parent,
                "title" | "subtitle" | "titleabbrev" | "term" | "entry" | "td" | "th" | "caption"
            )
        {
            is_inline(before) && is_inline(after)
        } else {
            true
        }
    }
}

fn raw_xml(nodes: &[DbNode]) -> String {
    String::from_utf8_lossy(&crate::emit_fragment(nodes)).into_owned()
}

fn raw(kind: &str, content: String) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, "docbook")
        .prop(prop::CONTENT, content)
}

/// Append text, joining it to a text node before it.
fn push_text(out: &mut Vec<Node>, text: &str) {
    if let Some(last) = out.last_mut()
        && last.kind.as_str() == node::TEXT
        && let Some(PropValue::String(mut content)) = last.props.remove(prop::CONTENT)
    {
        content.push_str(text);
        last.props.set(prop::CONTENT, content);
        return;
    }
    out.push(Node::new(node::TEXT).prop(prop::CONTENT, text.to_string()));
}

/// The parts of a name are separate elements, often with nothing between
/// them. Put a space there, as DocBook's processing expectations do.
fn separate_name_parts(nodes: &mut Vec<Node>) {
    fn is_part(n: &Node) -> bool {
        matches!(
            n.props.get_str("docbook:tag"),
            Some("honorific" | "firstname" | "givenname" | "othername" | "surname" | "lineage")
        )
    }
    if !nodes.windows(2).any(|w| is_part(&w[0]) && is_part(&w[1])) {
        return;
    }
    let mut after_part = false;
    for node in std::mem::take(nodes) {
        let part = is_part(&node);
        if after_part && part {
            nodes.push(Node::new(node::TEXT).prop(prop::CONTENT, " "));
        }
        after_part = part;
        nodes.push(node);
    }
}

/// Whether a comment or PI can stand in this scope as a raw node. It can't
/// where each child node has a role, as in lists and tables.
fn holds_flow(scope: Scope<'_>) -> bool {
    !scope.header
        && !scope.fields
        && !is_transparent(scope.parent)
        && !flattens_content(scope.parent)
        && !matches!(
            scope.parent,
            "itemizedlist"
                | "orderedlist"
                | "variablelist"
                | "procedure"
                | "substeps"
                | "calloutlist"
                | "table"
                | "informaltable"
                | "row"
                | "tr"
                | "mediaobject"
                | "inlinemediaobject"
                | "areaspec"
                | "areaset"
                | "programlistingco"
                | "qandaset"
                | "qandadiv"
                | "equation"
                | "informalequation"
                | "inlineequation"
        )
}

/// Wrappers with no node of their own: the parent's node takes the children.
fn is_transparent(name: &str) -> bool {
    matches!(
        name,
        "varlistentry"
            | "qandaentry"
            | "mathphrase"
            | "imageobject"
            | "textobject"
            | "tgroup"
            | "thead"
            | "tbody"
            | "tfoot"
    )
}

/// `<info>` and its DocBook 4 variants (`articleinfo`, `sect1info`, ...).
fn is_info(name: &str) -> bool {
    name == "info"
        || name.strip_suffix("info").is_some_and(|base| {
            is_block_element(base) && base != "para"
                || matches!(base, "block" | "blockquote" | "object" | "set")
        })
}

fn is_verbatim(name: &str) -> bool {
    matches!(
        name,
        "programlisting" | "screen" | "literallayout" | "synopsis" | "address"
    )
}

/// Elements whose node holds its content as a string property.
fn flattens_content(name: &str) -> bool {
    is_verbatim(name)
        || matches!(
            name,
            "code" | "literal" | "command" | "filename" | "option" | "computeroutput" | "userinput"
        )
}

/// Whether a node is lost when only the text is taken.
fn is_markup(node: &Node) -> bool {
    node.kind.as_str() != node::TEXT
}

/// Whether a node is a `<co/>` that [`collect_verbatim`] can represent.
fn is_marker(node: &Node) -> bool {
    node.props.get_str("docbook:tag") == Some("co")
        && node.children.is_empty()
        && node
            .props
            .iter()
            .all(|(key, _)| matches!(key.as_str(), "docbook:tag" | "docbook:label" | prop::ID))
}

/// Give the XLink attributes, written with `prefix`, the usual prefix.
fn rename_xlink(attrs: &[Attribute], prefix: &str) -> Vec<Attribute> {
    let rename = |attr: &Attribute| {
        let mut attr = attr.clone();
        if let Some(name) = attr.name.strip_prefix(prefix)
            && let Some(name) = name.strip_prefix(':')
        {
            attr.name = format!("xlink:{name}");
        }
        attr
    };
    attrs.iter().map(rename).collect()
}

/// Set the column span of the cells that name their first and last column.
fn resolve_column_names(group: &mut [Node]) {
    let mut columns: HashMap<String, i64> = HashMap::new();
    let mut column = 0i64;
    for spec in group.iter() {
        if spec.kind.as_str() == "docbook:colspec" {
            let number = spec.props.get_str("docbook:colnum");
            column = number
                .and_then(|n| n.parse().ok())
                .unwrap_or(column.saturating_add(1));
            if let Some(name) = spec.props.get_str("docbook:colname") {
                columns.insert(name.to_string(), column);
            }
        }
    }
    let rows = group
        .iter_mut()
        .filter(|n| n.kind.as_str() == node::TABLE_ROW);
    for cell in rows.flat_map(|row| &mut row.children) {
        let position = |key: &str| columns.get(cell.props.get_str(key)?).copied();
        if let (Some(first), Some(last)) = (position("docbook:namest"), position("docbook:nameend"))
            && last > first
        {
            let span = last.saturating_sub(first).saturating_add(1);
            cell.props.set(prop::COLSPAN, span);
        }
    }
}

/// Elements whose content model has no character data, so that whitespace in
/// them is indentation.
fn is_element_only(name: &str) -> bool {
    match name {
        "para" | "simpara" | "cmdsynopsis" | "funcsynopsis" => false,
        _ if is_verbatim(name) => false,
        "" | "personname" | "author" | "editor" | "othercredit" | "personblurb" | "affiliation"
        | "publisher" | "copyright" | "footnote" | "textobject" | "imageobject"
        | "inlinemediaobject" | "inlineequation" | "indexterm" | "keywordset" | "subjectset"
        | "subject" | "areaset" | "biblioentry" | "biblioset" => true,
        _ => is_info(name) || is_block_element(name),
    }
}

/// Whether `name` is a MathML root element, with or without a prefix.
fn is_mathml_root(name: &str) -> bool {
    name.rsplit(':').next() == Some("math")
}

/// Take the MathML marker span that [`Reader::element`] left out of an
/// equation's children.
fn split_mathml(children: Vec<Node>) -> (Option<String>, Vec<Node>) {
    let mut mathml = None;
    let mut rest = Vec::with_capacity(children.len());
    for child in children {
        if mathml.is_none() && child.props.get_str("docbook:tag") == Some("mathml-raw") {
            mathml = child.props.get_str(prop::CONTENT).map(str::to_string);
        } else {
            rest.push(child);
        }
    }
    (mathml, rest)
}

/// Build the math node of an equation element. MathML becomes `math:source`.
/// The other content models, `<mathphrase>` (inline markup) and
/// `<mediaobject>`, stay as child nodes, as does a title.
fn build_math_node(kind: &str, children: Vec<Node>) -> Node {
    let (mathml, rest) = split_mathml(children);
    let node = Node::new(kind).children(rest);
    match mathml {
        Some(source) => node
            .prop("math:source", source)
            .prop("math:format", "mathml"),
        None => node,
    }
}

fn get_attr<'a>(attrs: &'a [Attribute], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.name == key)
        .map(|a| a.value.as_str())
}

fn get_id(attrs: &[Attribute]) -> Option<&str> {
    get_attr(attrs, "xml:id").or_else(|| get_attr(attrs, "id"))
}

/// Attach the attributes every element can have, and those that
/// [`convert_element`] has no property for.
fn attach_generic_attrs(mut node: Node, name: &str, attrs: &[Attribute]) -> Node {
    if let Some(id) = get_id(attrs) {
        node = node.prop(prop::ID, id.to_string());
    }
    if let Some(role) = get_attr(attrs, "role") {
        node = node.prop("docbook:role", role.to_string());
    }
    if let Some(lang) = get_attr(attrs, "xml:lang")
        && !flattens_content(name)
    {
        node = node.prop(prop::LANGUAGE, lang.to_string());
    }
    let mut sources = HashMap::new();
    for attr in attrs {
        if !is_modeled_attr(name, attr) {
            node = node.prop(format!("{ATTR_PREFIX}{}", attr.name), attr.value.clone());
        }
        if attr.unresolved
            && let Some(source) = &attr.source
        {
            sources.insert(attr.value.clone(), PropValue::from(source.as_str()));
        }
    }
    if !sources.is_empty() {
        node = node.prop(ATTR_SOURCES, PropValue::Map(sources));
    }
    node
}

/// Whether an attribute reaches the IR as a property of its own, or is one
/// that the writer puts on every root element.
fn is_modeled_attr(name: &str, attr: &Attribute) -> bool {
    match attr.name.as_str() {
        "id" | "xml:id" | "role" => true,
        // `language` has the node property for these.
        "xml:lang" => !flattens_content(name),
        "xmlns" => attr.value == DOCBOOK_NS,
        "xmlns:xlink" => attr.value == XLINK_NS,
        "version" => attr.value == "5.0",
        "language" => flattens_content(name),
        "spacing" => matches!(name, "itemizedlist" | "orderedlist"),
        "numeration" => name == "orderedlist",
        "startingnumber" => name == "orderedlist" && attr.value.parse::<i64>().is_ok(),
        "url" | "xlink:href" | "xlink:type" | "xlink:role" | "xlink:title" => {
            matches!(name, "link" | "ulink" | "xref")
        }
        "linkend" => matches!(name, "link" | "xref" | "footnoteref"),
        "frame" => matches!(name, "table" | "informaltable"),
        "colsep" | "rowsep" => matches!(name, "table" | "informaltable"),
        "colname" | "colnum" | "colwidth" | "align" => name == "colspec",
        "morerows" => name == "entry" && attr.value.parse::<i64>().is_ok(),
        "colspan" | "rowspan" => matches!(name, "td" | "th") && html_span(&attr.value).is_some(),
        "namest" | "nameend" => name == "entry",
        "fileref" => matches!(name, "imagedata" | "graphic"),
        "renderas" => name == "bridgehead",
        "defaultlabel" => name == "qandaset",
        "class" => name == "biblioid",
        "relation" => matches!(name, "biblioset" | "bibliomset"),
        "label" => matches!(name, "co" | "area" | "areaset"),
        "units" | "otherunits" => matches!(name, "area" | "areaset" | "areaspec"),
        "coords" => name == "area",
        "arearefs" => name == "callout",
        _ => false,
    }
}

/// The value of `colspan` or `rowspan`. Zero, which stands for all rows up to
/// the end of the group, isn't a number of rows.
fn html_span(value: &str) -> Option<i64> {
    value.trim().parse().ok().filter(|n| *n > 0)
}

/// Elements that divide the document and whose title is a heading.
pub(super) fn is_division(name: &str) -> bool {
    matches!(
        name,
        "article"
            | "book"
            | "chapter"
            | "part"
            | "appendix"
            | "bibliography"
            | "preface"
            | "glossary"
            | "index"
            | "colophon"
            | "dedication"
            | "acknowledgements"
            | "reference"
    ) || is_section(name)
}

fn is_section(name: &str) -> bool {
    matches!(
        name,
        "section"
            | "simplesect"
            | "sect1"
            | "sect2"
            | "sect3"
            | "sect4"
            | "sect5"
            | "refsect1"
            | "refsect2"
            | "refsect3"
            | "refsection"
    )
}

/// The outline level of a `<title>` in this scope, if its parent is a
/// division of the document. Elsewhere (`table`, `example`, ...) a title is a
/// caption.
///
/// The top-level divisions are level 1, whether or not they are inside a
/// `<book>` or `<part>`, and each section adds one.
fn heading_level(scope: Scope<'_>) -> Option<i64> {
    match scope.parent {
        parent if is_section(parent) => Some(scope.sections + 1),
        parent if is_division(parent) => Some(1),
        parent if is_info(parent) => Some(scope.sections + 1),
        _ => None,
    }
}

/// An element with no node kind of its own, in inline content.
fn generic_span(name: &str, children: Vec<Node>) -> Node {
    Node::new(node::SPAN)
        .prop("docbook:tag", name.to_string())
        .children(children)
}

/// An element with no node kind of its own, in block content.
fn generic_div(name: &str, children: Vec<Node>) -> Node {
    Node::new(node::DIV)
        .prop("docbook:tag", name.to_string())
        .children(children)
}

/// Collect the `question`s and `answer`s of a `<qandaset>` or `<qandadiv>` in
/// one definition list after its other children. The content model puts all
/// `qandaentry`s last.
fn wrap_qanda_entries(children: Vec<Node>) -> Vec<Node> {
    let (entries, mut rest): (Vec<_>, Vec<_>) = children.into_iter().partition(|child| {
        matches!(
            child.kind.as_str(),
            node::DEFINITION_TERM | node::DEFINITION_DESC
        )
    });
    if !entries.is_empty() {
        rest.push(
            Node::new(node::DEFINITION_LIST)
                .prop("docbook:list-kind", "qanda")
                .children(entries),
        );
    }
    rest
}

/// Elements formatted as a displayed block, per the DocBook 5.2 reference.
pub(crate) fn is_block_element(tag: &str) -> bool {
    matches!(
        tag,
        "article"
            | "book"
            | "chapter"
            | "part"
            | "appendix"
            | "preface"
            | "colophon"
            | "acknowledgements"
            | "dedication"
            | "glossary"
            | "bibliography"
            | "index"
            | "section"
            | "sect1"
            | "sect2"
            | "sect3"
            | "sect4"
            | "sect5"
            | "simplesect"
            | "refentry"
            | "reference"
            | "refsect1"
            | "refsect2"
            | "refsect3"
            | "refsection"
            | "setindex"
            | "partintro"
            | "glossentry"
            | "glossdef"
            | "glossdiv"
            | "glosslist"
            | "indexentry"
            | "indexdiv"
            | "refnamediv"
            | "refsynopsisdiv"
            | "refmeta"
            | "entrytbl"
            | "bibliodiv"
            | "bibliolist"
            | "qandadiv"
            | "simplelist"
            | "toc"
            | "tocdiv"
            | "tocentry"
            | "productionset"
            | "production"
            | "productionrecap"
            | "constraintdef"
            | "msgset"
            | "para"
            | "simpara"
            | "formalpara"
            | "blockquote"
            | "epigraph"
            | "itemizedlist"
            | "orderedlist"
            | "listitem"
            | "variablelist"
            | "varlistentry"
            | "segmentedlist"
            | "procedure"
            | "step"
            | "substeps"
            | "programlisting"
            | "screen"
            | "literallayout"
            | "synopsis"
            | "cmdsynopsis"
            | "funcsynopsis"
            | "table"
            | "informaltable"
            | "tgroup"
            | "thead"
            | "tbody"
            | "tfoot"
            | "row"
            | "tr"
            | "figure"
            | "informalfigure"
            | "example"
            | "informalexample"
            | "equation"
            | "informalequation"
            | "mediaobject"
            | "note"
            | "tip"
            | "warning"
            | "caution"
            | "important"
            | "sidebar"
            | "abstract"
            | "qandaset"
            | "qandaentry"
            | "question"
            | "answer"
            | "task"
            | "revhistory"
            | "revision"
            | "authorgroup"
            | "legalnotice"
            | "programlistingco"
            | "areaspec"
            | "calloutlist"
            | "callout"
    )
}

/// Convert one element, whose children are already converted.
fn convert_element(name: &str, attrs: &[Attribute], children: Vec<Node>, scope: Scope<'_>) -> Node {
    let string = |key: &str| get_attr(attrs, key).map(str::to_string);
    let with = |mut node: Node, props: &[(&str, Option<String>)]| {
        for (key, value) in props {
            if let Some(value) = value {
                node = node.prop(*key, value.clone());
            }
        }
        node
    };

    let node = match name {
        "title" => match heading_level(scope) {
            Some(level) => Node::new(node::HEADING)
                .prop(prop::LEVEL, level)
                .children(children),
            None => Node::new(node::CAPTION).children(children),
        },
        // A heading outside the section hierarchy. `renderas` only says how
        // it looks.
        "bridgehead" => {
            let level = get_attr(attrs, "renderas")
                .and_then(|r| r.strip_prefix("sect"))
                .and_then(|n| n.parse::<i64>().ok())
                .map_or(4, |n| n.saturating_add(1));
            Node::new(node::HEADING)
                .prop(prop::LEVEL, level)
                .prop("docbook:tag", "bridgehead")
                .children(children)
        }

        "para" | "simpara" => {
            let node = Node::new(node::PARAGRAPH).children(children);
            if name == "simpara" {
                node.prop("docbook:tag", "simpara")
            } else {
                node
            }
        }
        "blockquote" => Node::new(node::BLOCKQUOTE).children(children),
        "note" | "tip" | "warning" | "caution" | "important" | "epigraph" => {
            Node::new(node::BLOCKQUOTE)
                .prop("docbook:type", name)
                .children(children)
        }
        "attribution" => Node::new("docbook:attribution").children(children),
        "abstract" => Node::new(node::DIV)
            .prop("html:class", "abstract")
            .children(children),

        "itemizedlist" | "orderedlist" => {
            let ordered = name == "orderedlist";
            let mut node = Node::new(node::LIST)
                .prop(prop::ORDERED, ordered)
                .children(children);
            if let Some(spacing) = get_attr(attrs, "spacing") {
                node = node.prop(prop::TIGHT, spacing == "compact");
            }
            if ordered && let Some(numeration) = get_attr(attrs, "numeration") {
                // The IR has CSS's `list-style-type` names.
                let style = NUMERATIONS
                    .iter()
                    .find(|(docbook, _)| *docbook == numeration)
                    .map_or(numeration, |(_, css)| css);
                node = node.prop(prop::LIST_STYLE, style.to_string());
            }
            if ordered
                && let Some(start) = get_attr(attrs, "startingnumber")
                && let Ok(start) = start.parse::<i64>()
            {
                node = node.prop(prop::START, start);
            }
            node
        }
        // Definition lists are flat: terms, then their descriptions.
        "listitem" if scope.parent == "varlistentry" => {
            Node::new(node::DEFINITION_DESC).children(children)
        }
        "listitem" => Node::new(node::LIST_ITEM).children(children),
        "variablelist" => Node::new(node::DEFINITION_LIST).children(children),
        "term" => Node::new(node::DEFINITION_TERM).children(children),

        "procedure" | "substeps" => Node::new(node::LIST)
            .prop(prop::ORDERED, true)
            .prop("docbook:tag", name)
            .children(children),
        "step" => Node::new(node::LIST_ITEM)
            .prop("docbook:tag", "step")
            .children(children),

        "qandaset" | "qandadiv" => {
            let label = (name == "qandaset").then(|| string("defaultlabel"));
            with(
                generic_div(name, wrap_qanda_entries(children)),
                &[("docbook:qanda-defaultlabel", label.flatten())],
            )
        }
        "question" => Node::new(node::DEFINITION_TERM).children(children),
        "answer" => Node::new(node::DEFINITION_DESC).children(children),

        "programlisting" | "screen" | "literallayout" | "synopsis" | "address" => {
            let (text, markers) = extract_verbatim_text(&children);
            let mut node = Node::new(node::CODE_BLOCK)
                .prop(prop::CONTENT, text)
                .prop("docbook:tag", name.to_string());
            if !markers.is_empty() {
                node = node.prop("docbook:callout-markers", PropValue::List(markers));
            }
            with(node, &[(prop::LANGUAGE, string("language"))])
        }
        // In a verbatim element, `extract_verbatim_text` takes this out.
        "co" => with(
            generic_span(name, children),
            &[("docbook:label", string("label"))],
        ),

        // `area`, `areaset` and `areaspec` are spans that carry a map. The
        // enclosing element collects it, up to the listing's node.
        "area" => {
            let mut map = attr_map(attrs, &["coords", "units", "otherunits", "label"]);
            map.insert("kind".to_string(), PropValue::from("area"));
            let alt = extract_text(&children);
            if !alt.is_empty() {
                map.insert("alt".to_string(), PropValue::String(alt));
            }
            Node::new(node::SPAN)
                .prop("docbook:tag", "area")
                .prop("docbook:area", PropValue::Map(map))
        }
        "areaset" | "areaspec" => {
            let mut map = attr_map(attrs, &["units", "otherunits", "label"]);
            if name == "areaset" {
                map.insert("kind".to_string(), PropValue::from("areaset"));
            }
            let areas = children
                .iter()
                .filter_map(|c| c.props.get("docbook:area").cloned())
                .collect();
            map.insert("areas".to_string(), PropValue::List(areas));
            let key = if name == "areaset" {
                "docbook:area"
            } else {
                "docbook:areas"
            };
            Node::new(node::SPAN)
                .prop("docbook:tag", name)
                .prop(key, PropValue::Map(map))
        }
        "programlistingco" => {
            let mut areas = None;
            let mut rest = Vec::new();
            for child in children {
                match child.props.get("docbook:areas") {
                    Some(map) => areas = Some(map.clone()),
                    None => rest.push(child),
                }
            }
            if let Some(areas) = areas
                && let Some(listing) = rest
                    .iter_mut()
                    .find(|c| c.kind.as_str() == node::CODE_BLOCK)
            {
                listing.props.set("docbook:areaspec", areas);
            }
            generic_div(name, rest)
        }
        "calloutlist" => Node::new(node::LIST)
            .prop("docbook:tag", "calloutlist")
            .children(children),
        "callout" => with(
            Node::new(node::LIST_ITEM)
                .prop("docbook:tag", "callout")
                .children(children),
            &[("docbook:arearefs", string("arearefs"))],
        ),

        "code" => with(
            Node::new(node::CODE).prop(prop::CONTENT, extract_text(&children)),
            &[(prop::LANGUAGE, string("language"))],
        ),
        "literal" | "command" | "filename" | "option" | "computeroutput" | "userinput" => with(
            Node::new(node::CODE)
                .prop(prop::CONTENT, extract_text(&children))
                .prop("docbook:tag", name),
            &[(prop::LANGUAGE, string("language"))],
        ),

        "emphasis" => {
            let kind = match get_attr(attrs, "role") {
                Some("strong" | "bold") => node::STRONG,
                Some("strikethrough") => node::STRIKEOUT,
                Some("underline") => node::UNDERLINE,
                Some("smallcaps") => node::SMALL_CAPS,
                _ => node::EMPHASIS,
            };
            Node::new(kind).children(children)
        }
        "subscript" => Node::new(node::SUBSCRIPT).children(children),
        "superscript" => Node::new(node::SUPERSCRIPT).children(children),
        "quote" => Node::new(node::QUOTED)
            .prop(
                prop::QUOTE_TYPE,
                match get_attr(attrs, "role") {
                    Some("single") => "single",
                    _ => "double",
                },
            )
            .children(children),
        "sbr" => Node::new(node::LINE_BREAK),

        "link" | "ulink" | "xref" => {
            let is_empty = children.is_empty();
            let mut node = Node::new(node::LINK).children(children);
            let url = get_attr(attrs, "url").or_else(|| get_attr(attrs, "xlink:href"));
            if let Some(url) = url {
                node = node.prop(prop::URL, url.to_string());
            } else if let Some(linkend) = get_attr(attrs, "linkend") {
                node = node.prop(prop::URL, format!("#{linkend}"));
                // An `xref`'s text is generated from its target. The target's
                // name stands in for that.
                if is_empty {
                    node = node.child(Node::new(node::TEXT).prop(prop::CONTENT, linkend));
                }
            }
            if name == "xref" {
                node = node.prop("docbook:tag", "xref");
            }
            with(
                node,
                &[
                    ("docbook:xlink-type", string("xlink:type")),
                    ("docbook:xlink-role", string("xlink:role")),
                    (prop::TITLE, string("xlink:title")),
                ],
            )
        }
        // A link target. The id is attached below.
        "anchor" => Node::new(node::LINK).prop("docbook:tag", "anchor"),

        "figure" | "informalfigure" => Node::new(node::FIGURE)
            .prop("docbook:tag", name)
            .children(children),
        "caption" => Node::new("figcaption")
            .prop("html:tag", "figcaption")
            .children(children),
        // The text alternative becomes the image's `alt`.
        "mediaobject" | "inlinemediaobject"
            if children.iter().any(|c| c.kind.as_str() == node::IMAGE) =>
        {
            let (mut images, rest): (Vec<_>, Vec<_>) = children
                .into_iter()
                .partition(|c| c.kind.as_str() == node::IMAGE);
            let alt = extract_text(&rest);
            let image = images.swap_remove(0);
            if alt.is_empty() {
                image
            } else {
                image.prop(prop::ALT, alt)
            }
        }
        "imagedata" | "graphic" if get_attr(attrs, "fileref").is_some() => {
            with(Node::new(node::IMAGE), &[(prop::URL, string("fileref"))])
        }

        "equation" | "informalequation" => build_math_node("math_display", children),
        "inlineequation" => build_math_node("math_inline", children),

        "table" | "informaltable" => {
            let mut title = None;
            let mut rest = Vec::with_capacity(children.len());
            for child in children {
                if title.is_none() && child.kind.as_str() == node::CAPTION {
                    // `title` is plain text. The writer uses the caption's
                    // own node where it says more.
                    title = Some(extract_text(&child.children));
                    if !child.props.is_empty() || child.children.iter().any(is_markup) {
                        rest.push(child);
                    }
                } else {
                    rest.push(child);
                }
            }
            // CALS tables have the footer before the body.
            rest.sort_by_key(|c| c.props.get_str("docbook:row-group") == Some("tfoot"));
            with(
                Node::new(node::TABLE).children(rest),
                &[
                    (prop::TITLE, title),
                    ("docbook:frame", string("frame")),
                    ("docbook:colsep", string("colsep")),
                    ("docbook:rowsep", string("rowsep")),
                ],
            )
        }
        "colspec" => with(
            Node::new("docbook:colspec"),
            &[
                ("docbook:colname", string("colname")),
                ("docbook:colnum", string("colnum")),
                ("docbook:colwidth", string("colwidth")),
                (prop::ALIGN, string("align")),
            ],
        ),
        "row" | "tr" => {
            // A body row of header cells would look like a header row.
            let is_plain = scope.row_group == Some("tbody")
                && children
                    .iter()
                    .any(|c| c.kind.as_str() != node::TABLE_HEADER);
            let node = Node::new(node::TABLE_ROW).children(children);
            match scope.row_group {
                Some(group) if !is_plain => node.prop("docbook:row-group", group),
                _ => node,
            }
        }
        "td" | "th" => {
            let is_header = name == "th" || scope.row_group == Some("thead");
            let kind = if is_header {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let mut node = Node::new(kind).children(children);
            for (key, prop) in [("colspan", prop::COLSPAN), ("rowspan", prop::ROWSPAN)] {
                if let Some(n) = get_attr(attrs, key).and_then(html_span) {
                    node = node.prop(prop, n);
                }
            }
            node
        }
        "entry" => {
            let kind = if scope.row_group == Some("thead") {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let mut node = Node::new(kind).children(children);
            // `morerows` counts the additional rows, `rowspan` all of them.
            if let Some(morerows) = get_attr(attrs, "morerows")
                && let Ok(n) = morerows.parse::<i64>()
            {
                node = node.prop(prop::ROWSPAN, n.saturating_add(1));
            }
            // Column names; see `resolve_column_names`.
            with(
                node,
                &[
                    ("docbook:namest", string("namest")),
                    ("docbook:nameend", string("nameend")),
                ],
            )
        }

        "footnote" => Node::new(node::FOOTNOTE_DEF).children(children),
        "footnoteref" if get_attr(attrs, "linkend").is_some() => with(
            Node::new(node::FOOTNOTE_REF),
            &[(prop::LABEL, string("linkend"))],
        ),

        "bibliography" => Node::new(node::BIBLIOGRAPHY).children(children),
        "biblioentry" | "bibliomixed" | "biblioset" | "bibliomset" => {
            build_bibliography_entry(name, attrs, children)
        }

        _ if is_block_element(name) => generic_div(name, children),
        _ => generic_span(name, children),
    };
    attach_generic_attrs(node, name, attrs)
}

/// DocBook's `numeration` values and the IR's `list_style` ones.
pub(super) const NUMERATIONS: [(&str, &str); 5] = [
    ("arabic", "decimal"),
    ("upperalpha", "upper-alpha"),
    ("loweralpha", "lower-alpha"),
    ("upperroman", "upper-roman"),
    ("lowerroman", "lower-roman"),
];

/// The id and the named attributes, as a map.
fn attr_map(attrs: &[Attribute], names: &[&str]) -> HashMap<String, PropValue> {
    let mut map: HashMap<String, PropValue> = names
        .iter()
        .filter_map(|&name| Some((name.to_string(), PropValue::from(get_attr(attrs, name)?))))
        .collect();
    if let Some(id) = get_id(attrs) {
        map.insert("id".to_string(), PropValue::from(id));
    }
    map
}

fn is_biblio_container(name: &str) -> bool {
    matches!(
        name,
        "biblioentry" | "bibliomixed" | "biblioset" | "bibliomset"
    )
}

/// Elements in a citation that group fields.
fn is_biblio_field_wrapper(name: &str) -> bool {
    matches!(
        name,
        "authorgroup" | "publisher" | "address" | "biblioset" | "bibliomset"
    )
}

/// Convert one child of a citation container. A `<pagenums>` range makes two
/// fields, and a wrapper makes as many as it holds.
fn convert_biblio_field(name: &str, attrs: &[Attribute], children: Vec<Node>) -> Vec<Node> {
    let role = match name {
        // A citation inside another, such as an article's journal.
        "biblioset" | "bibliomset" => return vec![build_bibliography_entry(name, attrs, children)],
        "authorgroup" => return children,
        // These hold either fields or text of their own.
        "publisher" | "address"
            if children
                .iter()
                .any(|c| c.kind.as_str() == node::BIBLIOGRAPHY_FIELD) =>
        {
            return children;
        }
        "pagenums" => return convert_pagenums(children),
        // `build_bibliography_entry` replaces this marker: a date is a
        // property of the entry.
        "date" | "pubdate" => {
            return vec![
                Node::new("docbook:_date")
                    .prop("docbook:tag", name.to_string())
                    .children(children),
            ];
        }
        "biblioid" => {
            let field = bib_field("identifier", name, children);
            return vec![match get_attr(attrs, "class") {
                Some(class) => field.prop(prop::FIELD_SCHEME, class),
                None => field,
            }];
        }
        "author" => "author",
        "editor" => "editor",
        "title" => "title",
        "publisher" | "publishername" => "publisher",
        "address" | "city" => "publisher_location",
        "edition" => "edition",
        "volumenum" => "volume",
        "issuenum" => "issue",
        _ => "misc",
    };
    vec![bib_field(role, name, children)]
}

/// A field with its role, and the element it came from.
fn bib_field(role: &str, tag: &str, children: Vec<Node>) -> Node {
    Node::new(node::BIBLIOGRAPHY_FIELD)
        .prop(prop::FIELD_ROLE, role.to_string())
        .prop("docbook:tag", tag.to_string())
        .children(children)
}

/// Split `first-last`, if both are plain numbers, into those and what is
/// between them.
fn split_page_range(text: &str) -> Option<(&str, &str, &str)> {
    let is_number = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let text = text.trim();
    let separator = text.trim_matches(|c: char| c.is_ascii_digit());
    let (first, last) = text
        .split_once(separator)
        .filter(|_| !separator.is_empty())?;
    let is_dash = matches!(separator.trim(), "-" | "\u{2013}" | "\u{2014}");
    (is_dash && is_number(first) && is_number(last)).then_some((first, separator, last))
}

fn convert_pagenums(children: Vec<Node>) -> Vec<Node> {
    let text = extract_text(&children);
    let is_number = !text.trim().is_empty() && text.trim().chars().all(|c| c.is_ascii_digit());
    if is_number {
        return vec![bib_field("page_first", "pagenums", children)];
    }
    if let Some((first, separator, last)) = split_page_range(&text) {
        let field = |role, page: &str| {
            let text = Node::new(node::TEXT).prop(prop::CONTENT, page);
            bib_field(role, "pagenums", vec![text])
        };
        let mut first = field("page_first", first);
        if separator != "-" {
            first = first.prop("docbook:page-separator", separator);
        }
        return vec![first, field("page_last", last)];
    }
    vec![bib_field("misc", "pagenums", children).prop("docbook:pagenums", text)]
}

/// Build the node of a citation, moving its date to a property if it has an
/// unambiguous one.
fn build_bibliography_entry(name: &str, attrs: &[Attribute], children: Vec<Node>) -> Node {
    let mut entry = Node::new(node::BIBLIOGRAPHY_ENTRY).prop("docbook:tag", name.to_string());
    if let Some(relation) = get_attr(attrs, "relation") {
        entry = entry.prop("docbook:biblioset-relation", relation.to_string());
    }
    let mut kids = Vec::with_capacity(children.len());
    for child in children {
        if child.kind.as_str() != "docbook:_date" {
            kids.push(child);
            continue;
        }
        let is_plain = child.props.get_str("docbook:tag") == Some("date") && child.props.len() == 1;
        match parse_bibliographic_date(&extract_text(&child.children)) {
            Some(date) if is_plain && !entry.props.contains(prop::DATE) => {
                entry = entry.prop(prop::DATE, PropValue::Map(date));
            }
            _ => {
                let mut field = child;
                field.kind = node::BIBLIOGRAPHY_FIELD.into();
                kids.push(field.prop(prop::FIELD_ROLE, "misc"));
            }
        }
    }
    attach_generic_attrs(entry.children(kids), name, attrs)
}

/// Parse an ISO 8601 date (`YYYY`, `YYYY-MM` or `YYYY-MM-DD`). DocBook dates
/// are free text, so anything else is left alone.
fn parse_bibliographic_date(text: &str) -> Option<HashMap<String, PropValue>> {
    const PARTS: [(&str, usize, i64); 3] = [("year", 4, 9999), ("month", 2, 12), ("day", 2, 31)];
    let mut map = HashMap::new();
    let mut parts = PARTS.iter();
    for part in text.trim().split('-') {
        let &(key, len, max) = parts.next()?;
        if part.len() != len || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let number: i64 = part.parse().ok()?;
        if number > max || (key != "year" && number == 0) {
            return None;
        }
        map.insert(key.to_string(), PropValue::Int(number));
    }
    Some(map)
}

/// Turn the children of the document's `<info>` into metadata: each field's
/// text under its element name, and its XML under `{name}_raw`, which the
/// writer puts back. A plain title only needs the text. Comments and the like
/// go to [`INFO_EXTRA`].
fn extract_metadata(nodes: &[Node], metadata: &mut Properties) {
    for node in nodes {
        if matches!(node.kind.as_str(), node::RAW_BLOCK | node::RAW_INLINE) {
            append_metadata(metadata, INFO_EXTRA, "", field_text(node).as_str());
            continue;
        }
        let tag = node.props.get_str("docbook:field").unwrap_or("info");
        let text = field_text(node);
        if !text.is_empty() {
            append_metadata(metadata, tag, "; ", &text);
        }
        if let Some(raw) = node.props.get_str("docbook:raw") {
            append_metadata(metadata, &format!("{tag}_raw"), "", raw);
        }
    }
}

/// A front-matter field's text, whichever node it was converted to.
fn field_text(node: &Node) -> String {
    match node.props.get_str(prop::CONTENT) {
        Some(content) => content.to_string(),
        None => extract_text(&node.children),
    }
}

/// Set a metadata field, or add to it if the element is repeated.
fn append_metadata(metadata: &mut Properties, key: &str, separator: &str, value: &str) {
    let value = match metadata.get_str(key) {
        Some(existing) => format!("{existing}{separator}{value}"),
        None => value.to_string(),
    };
    metadata.set(key, value);
}

fn extract_text(nodes: &[Node]) -> String {
    let mut text = String::new();
    push_node_text(nodes, &mut text);
    text
}

fn push_node_text(nodes: &[Node], text: &mut String) {
    for node in nodes {
        if matches!(
            node.kind.as_str(),
            node::TEXT | node::CODE | node::CODE_BLOCK
        ) && let Some(content) = node.props.get_str(prop::CONTENT)
        {
            text.push_str(content);
        }
        push_node_text(&node.children, text);
    }
}

/// The text of a verbatim element, and its `<co/>` markers with their offset
/// in it, in characters.
fn extract_verbatim_text(nodes: &[Node]) -> (String, Vec<PropValue>) {
    let mut text = String::new();
    let mut offset = 0;
    let mut markers = Vec::new();
    collect_verbatim(nodes, &mut text, &mut offset, &mut markers);
    (text, markers)
}

fn collect_verbatim(
    nodes: &[Node],
    text: &mut String,
    offset: &mut i64,
    markers: &mut Vec<PropValue>,
) {
    for node in nodes {
        if node.props.get_str("docbook:tag") == Some("co") {
            let mut map = HashMap::from([("offset".to_string(), PropValue::Int(*offset))]);
            for (key, prop) in [("id", prop::ID), ("label", "docbook:label")] {
                if let Some(value) = node.props.get_str(prop) {
                    map.insert(key.to_string(), PropValue::from(value));
                }
            }
            markers.push(PropValue::Map(map));
            continue;
        }
        if matches!(
            node.kind.as_str(),
            node::TEXT | node::CODE | node::CODE_BLOCK
        ) && let Some(content) = node.props.get_str(prop::CONTENT)
        {
            text.push_str(content);
            *offset += content.chars().count() as i64;
        }
        collect_verbatim(&node.children, text, offset, markers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_article() {
        let docbook = r#"<?xml version="1.0"?>
<article xmlns="http://docbook.org/ns/docbook">
  <title>Test Article</title>
  <para>Hello, world!</para>
</article>"#;

        let result = parse(docbook).unwrap();
        let doc = result.value;
        assert!(!doc.content.children.is_empty());
    }

    #[test]
    fn test_parse_sections() {
        let docbook = r#"<?xml version="1.0"?>
<article>
  <section>
    <title>Section 1</title>
    <para>Content</para>
  </section>
</article>"#;

        let result = parse(docbook).unwrap();
        let doc = result.value;
        assert!(!doc.content.children.is_empty());
    }

    #[test]
    fn test_parse_lists() {
        let docbook = r#"<?xml version="1.0"?>
<article>
  <itemizedlist>
    <listitem><para>Item 1</para></listitem>
    <listitem><para>Item 2</para></listitem>
  </itemizedlist>
</article>"#;

        let result = parse(docbook).unwrap();
        let doc = result.value;
        assert!(!doc.content.children.is_empty());
    }

    #[test]
    fn test_parse_code() {
        let docbook = r#"<?xml version="1.0"?>
<article>
  <programlisting language="rust">fn main() {}</programlisting>
</article>"#;

        let result = parse(docbook).unwrap();
        let doc = result.value;
        assert!(!doc.content.children.is_empty());
    }

    #[test]
    fn test_parse_emphasis() {
        let docbook = r#"<?xml version="1.0"?>
<article>
  <para><emphasis>italic</emphasis> and <emphasis role="strong">bold</emphasis></para>
</article>"#;

        let result = parse(docbook).unwrap();
        let doc = result.value;
        assert!(!doc.content.children.is_empty());
    }

    #[test]
    fn test_unresolvable_entity_preserved() {
        let docbook = r#"<article><para>a &custom; b</para></article>"#;
        let result = parse(docbook).unwrap();
        let doc = result.value;
        let article = &doc.content.children[0];
        let para = &article.children[0];
        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::RAW_INLINE)
        );
    }

    #[test]
    fn a_string_is_utf8_whatever_its_label() {
        let xml = "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><para>\u{e9}</para>";
        let text = |doc: &Document| extract_text(&doc.content.children);
        assert_eq!(text(&parse(xml).unwrap().value), "\u{e9}");
        let latin1 = xml.chars().map(|c| c as u8).collect::<Vec<_>>();
        assert_eq!(text(&parse_bytes(&latin1).unwrap().value), "\u{e9}");
    }

    #[test]
    fn unresolved_entities_have_warnings() {
        let xml = "<article xml:base=\"&b;\"><para>&custom;</para></article>";
        assert_eq!(parse(xml).unwrap().warnings.len(), 2);
    }

    #[test]
    fn xlink_with_another_prefix() {
        let xml = format!("<para xmlns:x=\"{XLINK_NS}\"><link x:href=\"u\">t</link></para>");
        let doc = parse(&xml).unwrap().value;
        let link = &doc.content.children[0].children[0];
        assert_eq!(link.props.get_str(prop::URL), Some("u"));
    }

    #[test]
    fn titles_of_all_divisions_are_headings() {
        for name in [
            "preface",
            "glossary",
            "index",
            "colophon",
            "dedication",
            "refsection",
        ] {
            let xml = format!("<{name}><title>T</title></{name}>");
            let doc = parse(&xml).unwrap().value;
            let title = &doc.content.children[0].children[0];
            assert_eq!(title.kind.as_str(), node::HEADING, "{name}");
        }
    }
}
