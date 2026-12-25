//! `rescribe::Document` → HTML.
//!
//! Translates rescribe's document IR to `crate::HtmlDoc`, then emits via
//! `crate::emit_with_options`/`crate::emit_fragment`. All HTML
//! serialization lives in the rest of this crate; this module is a thin
//! translator.

use crate::Node as HtmlNode;
use crate::ast::Span;
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
    Properties, ResourceId, ResourceMap, Severity, WarningKind,
};
use rescribe_std::{node, prop};
use std::collections::HashSet;

#[cfg(feature = "reader-ast")]
use super::read::{NAME_PREFIX, PROPERTY_NAMES, PROPERTY_PREFIX};

/// Emit the content of a document as an HTML fragment.
///
/// Metadata is only written by [`emit_full_document`].
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit the content of a document as an HTML fragment with custom options.
pub fn emit_with_options(
    doc: &Document,
    options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut ctx = ConvertContext::new(&doc.resources);

    let nodes = convert_nodes(&doc.content.children, &mut ctx);
    let html_doc = crate::HtmlDoc { nodes };
    ctx.report_unwritten(doc);
    let mut unwritten: Vec<&str> = doc
        .metadata
        .iter()
        .map(|(key, _)| key.as_str())
        .filter(|key| !DESCRIBES_ENCODING.contains(key))
        .collect();
    if !unwritten.is_empty() {
        unwritten.sort_unstable();
        ctx.warn(
            WarningKind::FeatureLost("metadata".into()),
            format!(
                "A fragment has no place for metadata: {}",
                unwritten.join(", ")
            ),
        );
    }

    let emit_opts = crate::EmitOptions {
        pretty: options.pretty,
    };
    let bytes = crate::emit_with_options(&html_doc, &emit_opts);

    Ok(ConversionResult::with_warnings(bytes, ctx.warnings))
}

/// Emit a document as a complete HTML document with doctype.
pub fn emit_full_document(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_full_document_with_options(doc, &EmitOptions::default())
}

/// Emit a document as a complete HTML document with doctype and options.
pub fn emit_full_document_with_options(
    doc: &Document,
    options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut ctx = ConvertContext::new(&doc.resources);

    let body_nodes = convert_nodes(&doc.content.children, &mut ctx);

    ctx.report_unwritten(doc);
    let (html_attrs, head) = convert_metadata(&doc.metadata, &mut ctx);
    let head = element("head", vec![], head);
    let body = element("body", vec![], body_nodes);
    let html_el = element("html", html_attrs, vec![head, body]);
    let doctype_part = |key: &str| doc.metadata.get_str(key).map(str::to_string);
    let doctype = HtmlNode::Doctype {
        name: doctype_part("html:doctype-name").unwrap_or_else(|| "html".into()),
        public_id: doctype_part("html:doctype-public").unwrap_or_default(),
        system_id: doctype_part("html:doctype-system").unwrap_or_default(),
        span: Span::NONE,
    };

    let html_doc = crate::HtmlDoc {
        nodes: vec![doctype, html_el],
    };

    let emit_opts = crate::EmitOptions {
        pretty: options.pretty,
    };
    let bytes = crate::emit_with_options(&html_doc, &emit_opts);

    Ok(ConversionResult::with_warnings(bytes, ctx.warnings))
}

/// Metadata about the encoding of the source. The output is always UTF-8.
const DESCRIBES_ENCODING: [&str; 2] = ["charset", "content-type"];

/// The attributes of `<html>` and the content of `<head>`.
fn convert_metadata(
    metadata: &Properties,
    ctx: &mut ConvertContext,
) -> (Vec<(String, String)>, Vec<HtmlNode>) {
    let mut entries: Vec<(&String, &PropValue)> = metadata
        .iter()
        .filter(|(key, _)| {
            !DESCRIBES_ENCODING.contains(&key.as_str())
                && !key.starts_with("html:doctype-")
                && *key != PROPERTY_NAMES
        })
        .collect();
    entries.sort_by_key(|(key, _)| *key);

    let property_names = metadata
        .get(PROPERTY_NAMES)
        .and_then(texts)
        .unwrap_or_default();
    // The `property` of the `<meta>` for a key, if it has one.
    let property_name = |key: &str| {
        let og_name = format!("og:{key}");
        if let Some(name) = key.strip_prefix(PROPERTY_PREFIX) {
            Some(name.to_string())
        } else if property_names.contains(&og_name) {
            Some(og_name)
        } else if key.starts_with("og:") || property_names.iter().any(|name| name == key) {
            Some(key.to_string())
        } else {
            None
        }
    };

    let mut html_attrs = Vec::new();
    // Ordered by rank: `<base>` has to come before links.
    let mut head = vec![(
        0,
        void_element("meta", vec![("charset".into(), "utf-8".into())]),
    )];
    for (key, value) in entries {
        let Some(mut values) = texts(value) else {
            ctx.warn(
                WarningKind::UnsupportedProperty(key.clone()),
                format!("Structured metadata dropped: {key}"),
            );
            continue;
        };
        if let Some(name) = property_name(key) {
            head.extend(values.into_iter().map(|value| {
                let attrs = vec![("property".into(), name.clone()), ("content".into(), value)];
                (4, void_element("meta", attrs))
            }));
            continue;
        }
        if matches!(key.as_str(), "base" | "lang" | "title") && values.len() > 1 {
            ctx.warn(
                WarningKind::UnsupportedProperty(key.clone()),
                format!("Only the first {key} is written"),
            );
            values.truncate(1);
        }
        for value in values {
            match key.as_str() {
                "lang" => html_attrs.push(("lang".into(), value)),
                "title" => {
                    let text = HtmlNode::Text {
                        content: value,
                        span: Span::NONE,
                    };
                    head.push((1, element("title", vec![], vec![text])));
                }
                "base" => head.push((2, void_element("base", vec![("href".into(), value)]))),
                "stylesheet" => {
                    let attrs = vec![("rel".into(), "stylesheet".into()), ("href".into(), value)];
                    head.push((3, void_element("link", attrs)));
                }
                _ => {
                    let name = key.strip_prefix(NAME_PREFIX).unwrap_or(key);
                    let attrs = vec![("name".into(), name.to_string()), ("content".into(), value)];
                    head.push((4, void_element("meta", attrs)));
                }
            }
        }
    }
    head.sort_by_key(|(rank, _)| *rank);
    (html_attrs, head.into_iter().map(|(_, node)| node).collect())
}

/// The value or values as text; `None` if they have structure.
fn texts(value: &PropValue) -> Option<Vec<String>> {
    match value {
        PropValue::String(s) => Some(vec![s.clone()]),
        PropValue::Int(i) => Some(vec![i.to_string()]),
        PropValue::Float(f) => Some(vec![f.to_string()]),
        PropValue::Bool(b) => Some(vec![b.to_string()]),
        PropValue::List(items) => items
            .iter()
            .map(|item| match texts(item)?.as_slice() {
                [text] if !matches!(item, PropValue::List(_)) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        PropValue::Map(_) => None,
    }
}

/// Context for Document → HtmlDoc conversion.
struct ConvertContext<'a> {
    warnings: Vec<FidelityWarning>,
    resources: &'a ResourceMap,
    /// Resources that an image was written with.
    used: HashSet<ResourceId>,
}

impl<'a> ConvertContext<'a> {
    fn new(resources: &'a ResourceMap) -> Self {
        Self {
            warnings: Vec::new(),
            resources,
            used: HashSet::new(),
        }
    }

    fn warn(&mut self, kind: WarningKind, message: String) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    /// Report the properties of `node` that are not among those `written`.
    fn lost_props(&mut self, node: &Node, written: &[&str]) {
        let mut lost: Vec<&str> = node
            .props
            .iter()
            .map(|(name, _)| name.as_str())
            .filter(|name| !written.contains(name))
            .collect();
        lost.sort_unstable();
        for name in lost {
            self.warn(
                WarningKind::UnsupportedProperty(name.to_string()),
                format!("Property {name} of {} not written", node.kind.as_str()),
            );
        }
    }

    /// Report the parts of the document outside its content, except metadata.
    /// Call after the content is converted.
    fn report_unwritten(&mut self, doc: &Document) {
        self.lost_props(&doc.content, &[]);
        let mut unused: Vec<ResourceId> = doc
            .resources
            .keys()
            .filter(|id| !self.used.contains(*id))
            .cloned()
            .collect();
        unused.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        for id in unused {
            let message = format!("Resource {} dropped: no image refers to it", id.as_str());
            self.warn(WarningKind::ResourceFailed(id), message);
        }
    }
}

/// Kinds whose output does not come from their children.
fn is_leaf(kind: &str) -> bool {
    matches!(
        kind,
        node::TEXT
            | node::CODE
            | node::CODE_BLOCK
            | node::IMAGE
            | node::HORIZONTAL_RULE
            | node::LINE_BREAK
            | node::SOFT_BREAK
            | node::RAW_BLOCK
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | "math_inline"
            | "math_display"
    )
}

/// Convert a sequence of rescribe nodes to html-fmt nodes, without recursion.
fn convert_nodes(nodes: &[Node], ctx: &mut ConvertContext) -> Vec<HtmlNode> {
    struct Frame<'a> {
        /// `None` for the outermost list.
        node: Option<&'a Node>,
        rest: std::slice::Iter<'a, Node>,
        done: Vec<HtmlNode>,
    }
    let mut stack = vec![Frame {
        node: None,
        rest: nodes.iter(),
        done: Vec::new(),
    }];
    while let Some(frame) = stack.last_mut() {
        if let Some(node) = frame.rest.next() {
            let mut children = node.children.as_slice();
            if is_leaf(node.kind.as_str()) && !children.is_empty() {
                children = &[];
                ctx.warn(
                    WarningKind::Simplified(node.kind.as_str().to_string()),
                    format!("Children of {} dropped", node.kind.as_str()),
                );
            }
            stack.push(Frame {
                node: Some(node),
                rest: children.iter(),
                done: Vec::new(),
            });
            continue;
        }
        let Some(Frame { node, done, .. }) = stack.pop() else {
            break;
        };
        let (Some(node), Some(parent)) = (node, stack.last_mut()) else {
            return done;
        };
        parent
            .done
            .extend(convert_node(node, parent.node, done, ctx));
    }
    Vec::new()
}

/// Convert a node whose children are converted already.
fn convert_node(
    node: &Node,
    parent: Option<&Node>,
    children: Vec<HtmlNode>,
    ctx: &mut ConvertContext,
) -> Vec<HtmlNode> {
    let mut nodes = match convert_node_content(node, parent, children, ctx) {
        Ok(nodes) => nodes,
        Err(children) => {
            ctx.lost_props(node, &[]);
            return children;
        }
    };
    let mut written = own_props(node, ctx);
    let from_props = attr_props(node);
    if let [HtmlNode::Element { tag, attrs, .. }] = nodes.as_mut_slice() {
        for (key, name, value) in &from_props {
            match attrs.iter().find(|(n, _)| n == name) {
                None => attrs.push((name.to_string(), value.clone())),
                Some((_, present)) if present == value => {}
                Some(_) => continue,
            }
            written.push(key);
        }
        if node.props.get_str("html:tag") == Some(tag) {
            written.push("html:tag");
        }
    }
    ctx.lost_props(node, &written);
    nodes
}

/// Properties, other than attributes of the element, that the node's converter
/// writes.
fn own_props(node: &Node, ctx: &ConvertContext) -> Vec<&'static str> {
    let props = &node.props;
    let is_string = |name: &&'static str| props.get_str(name).is_some();
    let is_int = |name: &&'static str| props.get_int(name).is_some();
    let strings = |names: &[&'static str]| names.iter().copied().filter(is_string).collect();
    match node.kind.as_str() {
        node::TEXT | node::CODE => strings(&[prop::CONTENT]),
        node::CODE_BLOCK => strings(&[prop::CONTENT, prop::LANGUAGE]),
        // One in another format is reported as a whole.
        node::RAW_BLOCK | node::RAW_INLINE => strings(&[prop::CONTENT, prop::FORMAT]),
        node::HEADING => match props.get_int(prop::LEVEL) {
            Some(1..=6) => vec![prop::LEVEL],
            _ => vec![],
        },
        node::LIST => match props.get_bool(prop::ORDERED) {
            Some(true) if is_int(&prop::START) => vec![prop::ORDERED, prop::START],
            Some(_) => vec![prop::ORDERED],
            None => vec![],
        },
        node::TABLE_CELL | node::TABLE_HEADER => [prop::COLSPAN, prop::ROWSPAN]
            .into_iter()
            .filter(is_int)
            .collect(),
        node::LINK => strings(&[prop::URL, prop::TITLE]),
        node::IMAGE => {
            let id = props
                .get_str(prop::RESOURCE_ID)
                .map(ResourceId::from_string);
            if id.is_some_and(|id| ctx.resources.contains_key(&id)) {
                strings(&[prop::RESOURCE_ID, prop::ALT, prop::TITLE])
            } else {
                strings(&[prop::RESOURCE_ID, prop::URL, prop::ALT, prop::TITLE])
            }
        }
        node::SPAN if props.get_str("html:tag") == Some("abbr") => strings(&[prop::TITLE]),
        node::FOOTNOTE_REF | node::FOOTNOTE_DEF => strings(&[prop::LABEL]),
        node::QUOTED if props.get_str(prop::QUOTE_TYPE) == Some("double") => {
            vec![prop::QUOTE_TYPE]
        }
        "math_inline" | "math_display" => match props.get_str("math:format") {
            Some("mathml" | "latex" | "tex") => strings(&["math:source", "math:format"]),
            _ => strings(&["math:source"]),
        },
        _ => vec![],
    }
}

/// Attributes that any element can take from the node: property, attribute
/// name and value.
fn attr_props(node: &Node) -> Vec<(&str, &str, String)> {
    let props = &node.props;
    let classes = match props.get(prop::CLASSES) {
        Some(PropValue::List(_)) => props
            .get(prop::CLASSES)
            .and_then(texts)
            .map(|classes| classes.join(" ")),
        _ => props.get_str(prop::CLASSES).map(str::to_string),
    };
    let string = |name: &str| props.get_str(name).map(str::to_string);
    let mut attrs = vec![(prop::ID, "id", string(prop::ID))];
    // Other readers use `html:class`.
    if props.contains(prop::CLASSES) {
        attrs.push((prop::CLASSES, "class", classes));
    } else {
        attrs.push(("html:class", "class", string("html:class")));
    }
    attrs.push(("html:lang", "lang", string("html:lang")));
    attrs.push(("html:dir", "dir", string("html:dir")));
    attrs.push(("html:style", "style", string("html:style")));
    let mut kept: Vec<_> = props
        .iter()
        .filter_map(|(key, value)| match value {
            PropValue::String(value) => {
                let name = key.strip_prefix("html:attr:")?;
                is_attr_name(name).then(|| (key.as_str(), name, Some(value.clone())))
            }
            _ => None,
        })
        .collect();
    kept.sort();
    attrs.extend(kept);
    attrs
        .into_iter()
        .filter_map(|(key, name, value)| Some((key, name, value?)))
        .collect()
}

/// Whether the parser reads `name` back as one attribute name.
fn is_attr_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| !matches!(c, '/' | '>' | '\0') && !c.is_ascii_whitespace())
        && chars.all(|c| !matches!(c, '=' | '/' | '>' | '\0') && !c.is_ascii_whitespace())
}

/// The element the node was read from, if it is one of `variants`.
fn variant<'a>(node: &'a Node, default: &'a str, variants: &[&str]) -> &'a str {
    node.props
        .get_str("html:tag")
        .filter(|tag| variants.contains(tag))
        .unwrap_or(default)
}

/// `Err` gives the children back for a node that is itself not written.
fn convert_node_content(
    node: &Node,
    parent: Option<&Node>,
    children: Vec<HtmlNode>,
    ctx: &mut ConvertContext,
) -> Result<Vec<HtmlNode>, Vec<HtmlNode>> {
    let nodes = match node.kind.as_str() {
        node::DOCUMENT => return Err(children),
        node::PARAGRAPH => vec![element("p", common_attrs(node), children)],
        node::HEADING => vec![convert_heading(node, children)],
        node::CODE_BLOCK => vec![convert_code_block(node)],
        node::BLOCKQUOTE => vec![element("blockquote", common_attrs(node), children)],
        node::LIST => vec![convert_list(node, children)],
        node::LIST_ITEM => vec![element("li", common_attrs(node), children)],
        node::TABLE => vec![element("table", vec![], children)],
        node::TABLE_HEAD => vec![element("thead", vec![], children)],
        node::TABLE_BODY => vec![element("tbody", vec![], children)],
        node::TABLE_FOOT => vec![element("tfoot", vec![], children)],
        node::TABLE_ROW => vec![element("tr", vec![], children)],
        node::TABLE_CELL => vec![convert_table_cell(node, "td", children)],
        node::TABLE_HEADER => vec![convert_table_cell(node, "th", children)],
        node::FIGURE => vec![element("figure", vec![], children)],
        node::CAPTION => vec![element(
            if parent.is_some_and(|p| p.kind.as_str() == node::TABLE) {
                "caption"
            } else {
                "figcaption"
            },
            vec![],
            children,
        )],
        node::HORIZONTAL_RULE => vec![void_element("hr", vec![])],
        node::DIV => vec![convert_div(node, children)],
        node::RAW_BLOCK => convert_raw(node, ctx),
        node::DEFINITION_LIST => vec![element("dl", vec![], children)],
        node::DEFINITION_TERM => vec![element("dt", vec![], children)],
        node::DEFINITION_DESC => vec![element("dd", vec![], children)],
        node::TEXT => convert_text(node),
        node::EMPHASIS => vec![element(
            variant(node, "em", &["i"]),
            common_attrs(node),
            children,
        )],
        node::STRONG => vec![element(
            variant(node, "strong", &["b"]),
            common_attrs(node),
            children,
        )],
        node::STRIKEOUT => vec![element(
            variant(node, "del", &["s", "strike"]),
            common_attrs(node),
            children,
        )],
        node::UNDERLINE => vec![element("u", common_attrs(node), children)],
        node::SUBSCRIPT => vec![element("sub", common_attrs(node), children)],
        node::SUPERSCRIPT => vec![element("sup", common_attrs(node), children)],
        node::CODE => vec![convert_inline_code(node)],
        node::LINK => vec![convert_link(node, children)],
        node::IMAGE => vec![convert_image(node, ctx)],
        node::LINE_BREAK => vec![void_element("br", vec![])],
        node::SOFT_BREAK => vec![HtmlNode::Text {
            content: "\n".into(),
            span: Span::NONE,
        }],
        node::SPAN => vec![convert_span(node, children)],
        node::RAW_INLINE => convert_raw(node, ctx),
        node::FOOTNOTE_REF => vec![convert_footnote_ref(node)],
        node::FOOTNOTE_DEF => vec![convert_footnote_def(node, children)],
        node::SMALL_CAPS => vec![element("small", common_attrs(node), children)],
        node::QUOTED => vec![element("q", vec![], children)],
        "math_inline" => convert_math(node, false, ctx),
        "math_display" => convert_math(node, true, ctx),
        _ => {
            ctx.warn(
                WarningKind::UnsupportedNode(node.kind.as_str().to_string()),
                format!("Unknown node type: {}", node.kind.as_str()),
            );
            return Err(children);
        }
    };
    Ok(nodes)
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Build an html-fmt element node.
fn element(tag: &str, attrs: Vec<(String, String)>, children: Vec<HtmlNode>) -> HtmlNode {
    HtmlNode::Element {
        tag: tag.into(),
        attrs,
        children,
        self_closing: false,
        span: Span::NONE,
    }
}

/// Build an element whose tag name comes from the document.
fn container(tag: &str, attrs: Vec<(String, String)>, children: Vec<HtmlNode>) -> HtmlNode {
    if children.is_empty() && crate::is_void_element(tag) {
        void_element(tag, attrs)
    } else {
        element(tag, attrs, children)
    }
}

/// Build a void (self-closing) html-fmt element.
fn void_element(tag: &str, attrs: Vec<(String, String)>) -> HtmlNode {
    HtmlNode::Element {
        tag: tag.into(),
        attrs,
        children: vec![],
        self_closing: true,
        span: Span::NONE,
    }
}

/// The global attributes among [`attr_props`]. Calling this places them before
/// an element's own attributes; without it they come after.
fn common_attrs(node: &Node) -> Vec<(String, String)> {
    attr_props(node)
        .into_iter()
        .filter(|(key, ..)| !key.starts_with("html:attr:"))
        .map(|(_, name, value)| (name.to_string(), value))
        .collect()
}

// ── Node-specific converters ────────────────────────────────────────────────

fn convert_heading(node: &Node, children: Vec<HtmlNode>) -> HtmlNode {
    let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
    let tag = match level {
        1 => "h1",
        2 => "h2",
        3 => "h3",
        4 => "h4",
        5 => "h5",
        _ => "h6",
    };
    element(tag, common_attrs(node), children)
}

fn convert_code_block(node: &Node) -> HtmlNode {
    let mut code_attrs = Vec::new();
    if let Some(lang) = node.props.get_str(prop::LANGUAGE) {
        code_attrs.push(("class".into(), format!("language-{lang}")));
    }

    let content = node.props.get_str(prop::CONTENT).unwrap_or("");
    let code = element(
        "code",
        code_attrs,
        vec![HtmlNode::Text {
            content: content.into(),
            span: Span::NONE,
        }],
    );
    element("pre", vec![], vec![code])
}

fn convert_list(node: &Node, children: Vec<HtmlNode>) -> HtmlNode {
    let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
    let tag = if ordered { "ol" } else { "ul" };
    let mut attrs = Vec::new();
    if ordered
        && let Some(start) = node.props.get_int(prop::START)
        && start != 1
    {
        attrs.push(("start".into(), start.to_string()));
    }
    element(tag, attrs, children)
}

fn convert_table_cell(node: &Node, tag: &str, children: Vec<HtmlNode>) -> HtmlNode {
    let mut attrs = Vec::new();
    if let Some(colspan) = node.props.get_int(prop::COLSPAN)
        && colspan != 1
    {
        attrs.push(("colspan".into(), colspan.to_string()));
    }
    if let Some(rowspan) = node.props.get_int(prop::ROWSPAN)
        && rowspan != 1
    {
        attrs.push(("rowspan".into(), rowspan.to_string()));
    }
    element(tag, attrs, children)
}

fn convert_div(node: &Node, children: Vec<HtmlNode>) -> HtmlNode {
    let tag = node.props.get_str("html:tag").unwrap_or("div");
    container(tag, common_attrs(node), children)
}

fn convert_raw(node: &Node, ctx: &mut ConvertContext) -> Vec<HtmlNode> {
    let format = node.props.get_str(prop::FORMAT).unwrap_or("html");
    if format == "html"
        && let Some(content) = node.props.get_str(prop::CONTENT)
    {
        return vec![HtmlNode::Raw {
            content: content.into(),
            span: Span::NONE,
        }];
    }
    ctx.warn(
        WarningKind::UnsupportedNode(format!("{}:{format}", node.kind.as_str())),
        format!("Raw {format} content dropped"),
    );
    vec![]
}

fn convert_text(node: &Node) -> Vec<HtmlNode> {
    if let Some(content) = node.props.get_str(prop::CONTENT) {
        vec![HtmlNode::Text {
            content: content.into(),
            span: Span::NONE,
        }]
    } else {
        vec![]
    }
}

fn convert_inline_code(node: &Node) -> HtmlNode {
    let content = node.props.get_str(prop::CONTENT).unwrap_or("");
    element(
        "code",
        common_attrs(node),
        vec![HtmlNode::Text {
            content: content.into(),
            span: Span::NONE,
        }],
    )
}

fn convert_link(node: &Node, children: Vec<HtmlNode>) -> HtmlNode {
    let mut attrs = Vec::new();
    if let Some(url) = node.props.get_str(prop::URL) {
        attrs.push(("href".into(), url.into()));
    }
    if let Some(title) = node.props.get_str(prop::TITLE) {
        attrs.push(("title".into(), title.into()));
    }
    element("a", attrs, children)
}

fn convert_image(node: &Node, ctx: &mut ConvertContext) -> HtmlNode {
    let mut attrs = Vec::new();

    let resource_id = node
        .props
        .get_str(prop::RESOURCE_ID)
        .map(ResourceId::from_string);
    if let Some(resource) = resource_id.as_ref().and_then(|id| ctx.resources.get(id)) {
        let data_uri = format!(
            "data:{};base64,{}",
            resource.mime_type,
            base64_encode(&resource.data)
        );
        attrs.push(("src".into(), data_uri));
        ctx.used.extend(resource_id);
    } else if let Some(url) = node.props.get_str(prop::URL) {
        attrs.push(("src".into(), url.into()));
    } else if let Some(id) = resource_id {
        ctx.warn(
            WarningKind::ResourceFailed(id),
            "Image without its data: the document has no such resource".into(),
        );
    }

    if let Some(alt) = node.props.get_str(prop::ALT) {
        attrs.push(("alt".into(), alt.into()));
    }
    if let Some(title) = node.props.get_str(prop::TITLE) {
        attrs.push(("title".into(), title.into()));
    }

    void_element("img", attrs)
}

fn convert_span(node: &Node, children: Vec<HtmlNode>) -> HtmlNode {
    let tag = node.props.get_str("html:tag").unwrap_or("span");
    let mut attrs = common_attrs(node);
    // <abbr> carries its expansion in the title attribute.
    if tag == "abbr"
        && let Some(title) = node.props.get_str(prop::TITLE)
    {
        attrs.push(("title".into(), title.into()));
    }
    container(tag, attrs, children)
}

/// Footnote reference convention: `<sup class="footnote-ref"><a href="#fn-{label}">{label}</a></sup>`.
/// The `footnote-ref` class name and `#fn-{label}` href are the anchor the
/// reader (`rescribe::read`) pattern-matches on to reconstruct
/// `footnote_ref`; see `convert_container`'s "sup" arm there.
fn convert_footnote_ref(node: &Node) -> HtmlNode {
    let label = node.props.get_str(prop::LABEL).unwrap_or("?");
    element(
        "sup",
        vec![("class".into(), "footnote-ref".into())],
        vec![element(
            "a",
            vec![
                ("href".into(), format!("#fn-{label}")),
                ("id".into(), format!("fnref-{label}")),
            ],
            vec![HtmlNode::Text {
                content: label.into(),
                span: Span::NONE,
            }],
        )],
    )
}

/// Footnote definition convention: a `<div id="fn-{label}" class="footnote">`
/// wrapping a visible `<sup class="footnote-label">` marker, the real content
/// in a `<span class="footnote-content">` (the part the reader extracts
/// back out), and a `<a class="footnote-back">` backlink to the reference.
/// The marker and backlink are purely derived from `label` and are not
/// read back — only the content span round-trips — so this stays lossless
/// while still rendering like the common CMS "backlink" convention.
fn convert_footnote_def(node: &Node, children: Vec<HtmlNode>) -> HtmlNode {
    let label = node.props.get_str(prop::LABEL).unwrap_or("?");
    let marker = element(
        "sup",
        vec![("class".into(), "footnote-label".into())],
        vec![HtmlNode::Text {
            content: label.into(),
            span: Span::NONE,
        }],
    );
    let content = element(
        "span",
        vec![("class".into(), "footnote-content".into())],
        children,
    );
    let backlink = element(
        "a",
        vec![
            ("href".into(), format!("#fnref-{label}")),
            ("class".into(), "footnote-back".into()),
        ],
        vec![HtmlNode::Text {
            content: "\u{21a9}".into(),
            span: Span::NONE,
        }],
    );

    element(
        "div",
        vec![
            ("id".into(), format!("fn-{label}")),
            ("class".into(), "footnote".into()),
        ],
        vec![marker, content, backlink],
    )
}

/// Convert a math_inline/math_display node to HTML.
///
/// If `math:format` is `mathml`, `math:source` already holds a verbatim
/// `<math>…</math>` fragment (captured raw by the reader — see
/// `convert_mathml` in `rescribe::read`) and is spliced back in unescaped.
/// Otherwise `math:source` is treated as LaTeX and wrapped in the
/// `\(…\)` / `\[…\]` convention.
fn convert_math(node: &Node, display: bool, ctx: &mut ConvertContext) -> Vec<HtmlNode> {
    let Some(source) = node.props.get_str("math:source") else {
        ctx.warn(
            WarningKind::UnsupportedNode(node.kind.as_str().to_string()),
            "Math without source dropped".into(),
        );
        return vec![];
    };

    if node.props.get_str("math:format") == Some("mathml") {
        return vec![HtmlNode::Raw {
            content: source.into(),
            span: Span::NONE,
        }];
    }

    let (tag, content) = if display {
        ("div", format!("\\[{source}\\]"))
    } else {
        ("span", format!("\\({source}\\)"))
    };
    let class = if display {
        "math math-display"
    } else {
        "math math-inline"
    };
    vec![element(
        tag,
        vec![("class".into(), class.into())],
        vec![HtmlNode::Text {
            content,
            span: Span::NONE,
        }],
    )]
}

/// Base64 encode bytes.
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut result = String::with_capacity(data.len().div_ceil(3) * 4);

    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);

        result.push(ALPHABET[(b0 >> 2) as usize] as char);
        result.push(ALPHABET[((b0 & 0x03) << 4 | b1 >> 4) as usize] as char);

        if chunk.len() > 1 {
            result.push(ALPHABET[((b1 & 0x0f) << 2 | b2 >> 6) as usize] as char);
        } else {
            result.push('=');
        }

        if chunk.len() > 2 {
            result.push(ALPHABET[(b2 & 0x3f) as usize] as char);
        } else {
            result.push('=');
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use builder::html;

    fn emit_str(doc: &Document) -> String {
        let result = emit(doc).unwrap();
        String::from_utf8(result.value).unwrap()
    }

    #[test]
    fn metadata_survives_a_full_document() {
        let input = "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"s.dtd\">\
            <html lang=\"en\"><head><meta charset=\"utf-8\"><title>A &amp; B</title><base href=\"/x/\">\
            <link rel=\"stylesheet\" href=\"a.css\"><link rel=\"stylesheet\" href=\"b.css\">\
            <meta name=\"author\" content=\"y\"><meta name=\"author\" content=\"x\">\
            <meta property=\"og:title\" content=\"C\"></head><body><p>x</p></body></html>";
        let doc = crate::rescribe::parse(input).unwrap().value;
        let written = emit_full_document(&doc).unwrap();
        assert!(written.warnings.is_empty(), "{:?}", written.warnings);
        assert_eq!(String::from_utf8(written.value).unwrap(), input);
        assert_eq!(emit(&doc).unwrap().warnings.len(), 1);
    }

    fn emit_one(node: Node) -> (String, Vec<String>) {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(node));
        let result = emit(&doc).unwrap();
        let mut lost = Vec::new();
        for warning in result.warnings {
            if let WarningKind::UnsupportedProperty(name) = warning.kind {
                lost.push(name);
            }
        }
        (String::from_utf8(result.value).unwrap(), lost)
    }

    #[test]
    fn unwritten_properties_are_reported() {
        let cases: Vec<(Node, &str, &[&str])> = vec![
            (
                Node::new(node::SPAN)
                    .prop("style:color", "red")
                    .prop(prop::ID, "a"),
                "<span id=\"a\"></span>",
                &["style:color"],
            ),
            (
                Node::new(node::QUOTED).prop(prop::QUOTE_TYPE, "single"),
                "<q></q>",
                &["quote_type"],
            ),
            (
                Node::new(node::QUOTED).prop(prop::QUOTE_TYPE, "double"),
                "<q></q>",
                &[],
            ),
            (
                Node::new(node::HEADING).prop(prop::LEVEL, 7i64),
                "<h6></h6>",
                &["level"],
            ),
            (
                Node::new(node::LIST)
                    .prop(prop::START, 3i64)
                    .prop(prop::TIGHT, true),
                "<ul></ul>",
                &["start", "tight"],
            ),
            (
                Node::new(node::LIST_ITEM).prop(prop::CHECKED, true),
                "<li></li>",
                &["checked"],
            ),
            (
                Node::new(node::PARAGRAPH).prop("html:tag", "x"),
                "<p></p>",
                &["html:tag"],
            ),
            (
                Node::new(node::PARAGRAPH)
                    .prop(prop::CLASSES, PropValue::List(vec!["a".into(), "b".into()])),
                "<p class=\"a b\"></p>",
                &[],
            ),
            (
                Node::new(node::DIV).prop("html:class", "a"),
                "<div class=\"a\"></div>",
                &[],
            ),
            (
                Node::new(node::TEXT)
                    .prop(prop::CONTENT, "a")
                    .prop(prop::ID, "b"),
                "a",
                &["id"],
            ),
            (
                Node::new(node::LINK)
                    .prop(prop::URL, "a")
                    .prop("html:attr:href", "b")
                    .prop("html:attr:c d", "e"),
                "<a href=\"a\"></a>",
                &["html:attr:c d", "html:attr:href"],
            ),
            (
                Node::new("unknown")
                    .prop(prop::ID, "a")
                    .child(Node::new(node::PARAGRAPH)),
                "<p></p>",
                &["id"],
            ),
        ];
        for (node, html, lost) in cases {
            let name = format!("{node:?}");
            let (written, reported) = emit_one(node);
            assert_eq!(written, html, "{name}");
            assert_eq!(reported, lost, "{name}");
        }
    }

    #[test]
    fn unwritten_document_parts_are_reported() {
        let mut doc = Document::new().with_content(Node::new(node::DOCUMENT).prop("x", "y"));
        doc.resources.insert(
            ResourceId::from_string("a"),
            rescribe_core::Resource::new("image/png", vec![1]),
        );
        assert_eq!(emit(&doc).unwrap().warnings.len(), 2);
        assert_eq!(emit_full_document(&doc).unwrap().warnings.len(), 2);
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let mut content = Node::new(node::PARAGRAPH);
        for _ in 0..100_000 {
            content = Node::new(node::DIV).child(content);
        }
        let doc = Document::new().with_content(content);
        let written = emit(&doc).unwrap().value;
        assert_eq!(written.len(), 11 * 99_999 + 7);
        // Dropping it would recurse.
        std::mem::forget(doc);
    }

    #[test]
    fn unwritable_content_is_reported() {
        let raw = Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "latex")
            .prop(prop::CONTENT, "\\x");
        let image = Node::new(node::IMAGE).prop(prop::RESOURCE_ID, "missing");
        let code = Node::new(node::CODE)
            .prop(prop::CONTENT, "a")
            .child(Node::new(node::TEXT).prop(prop::CONTENT, "b"));
        let math = Node::new("math_inline");
        for node in [raw, image, code, math] {
            let kind = node.kind.clone();
            let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(node));
            assert_eq!(emit(&doc).unwrap().warnings.len(), 1, "{kind:?}");
        }
        let mut doc = Document::new();
        doc.metadata.set("x", PropValue::Map(Default::default()));
        assert_eq!(emit_full_document(&doc).unwrap().warnings.len(), 1);
    }

    #[test]
    fn test_emit_paragraph() {
        let doc = html(|d| d.p(|i| i.text("Hello, world!")));
        let output = emit_str(&doc);
        assert_eq!(output, "<p>Hello, world!</p>");
    }

    #[test]
    fn test_emit_heading() {
        let doc = html(|d| d.h2(|i| i.text("Title")));
        let output = emit_str(&doc);
        assert_eq!(output, "<h2>Title</h2>");
    }

    #[test]
    fn test_emit_emphasis() {
        let doc = html(|d| d.p(|i| i.em(|i| i.text("italic"))));
        let output = emit_str(&doc);
        assert_eq!(output, "<p><em>italic</em></p>");
    }

    #[test]
    fn test_emit_link() {
        let doc = html(|d| d.p(|i| i.a("https://example.com", |i| i.text("link"))));
        let output = emit_str(&doc);
        assert_eq!(output, "<p><a href=\"https://example.com\">link</a></p>");
    }

    #[test]
    fn test_emit_code_block() {
        let doc = html(|d| d.pre_lang("rust", "fn main() {}"));
        let output = emit_str(&doc);
        assert_eq!(
            output,
            "<pre><code class=\"language-rust\">fn main() {}</code></pre>"
        );
    }

    #[test]
    fn test_emit_list() {
        let doc = html(|d| d.ul(|l| l.li(|i| i.text("item 1")).li(|i| i.text("item 2"))));
        let output = emit_str(&doc);
        assert!(output.contains("<ul>"));
        assert!(output.contains("<li>"));
        assert!(output.contains("item 1"));
        assert!(output.contains("item 2"));
    }

    #[test]
    fn test_emit_image() {
        let doc = html(|d| d.p(|i| i.img("test.png", "Test image")));
        let output = emit_str(&doc);
        assert!(output.contains("<img src=\"test.png\" alt=\"Test image\">"));
    }

    #[test]
    fn test_escape_html() {
        let doc = html(|d| d.p(|i| i.text("<script>alert('xss')</script>")));
        let output = emit_str(&doc);
        assert!(output.contains("&lt;script&gt;"));
        assert!(!output.contains("<script>"));
    }

    #[test]
    fn test_pretty_print_list() {
        let doc = html(|d| d.ul(|l| l.li(|i| i.text("item 1")).li(|i| i.text("item 2"))));

        // Default (not pretty)
        let output = emit_str(&doc);
        assert!(!output.contains('\n'));

        // Pretty mode
        let options = EmitOptions {
            pretty: true,
            ..Default::default()
        };
        let result = emit_with_options(&doc, &options).unwrap();
        let pretty_output = String::from_utf8(result.value).unwrap();

        // Should have newlines and indentation
        assert!(pretty_output.contains('\n'));
        assert!(pretty_output.contains("  <li>"));
    }

    #[test]
    fn test_emit_footnote() {
        let footnote_ref = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, "1");
        let footnote_def = Node::new(node::FOOTNOTE_DEF)
            .prop(prop::LABEL, "1")
            .children(vec![Node::new(node::TEXT).prop(prop::CONTENT, "A note.")]);
        let para = Node::new(node::PARAGRAPH).children(vec![
            Node::new(node::TEXT).prop(prop::CONTENT, "Text."),
            footnote_ref,
        ]);
        let root = Node::new(node::DOCUMENT).children(vec![para, footnote_def]);
        let doc = Document::new().with_content(root);

        let output = emit_str(&doc);
        assert_eq!(
            output,
            "<p>Text.<sup class=\"footnote-ref\"><a href=\"#fn-1\" id=\"fnref-1\">1</a></sup></p>\
             <div id=\"fn-1\" class=\"footnote\">\
             <sup class=\"footnote-label\">1</sup>\
             <span class=\"footnote-content\">A note.</span>\
             <a href=\"#fnref-1\" class=\"footnote-back\">\u{21a9}</a></div>"
        );
    }

    #[test]
    fn test_emit_math_inline_latex() {
        let math = Node::new("math_inline").prop("math:source", "x^2");
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(vec![math]));
        let output = emit_str(&doc);
        assert_eq!(output, "<span class=\"math math-inline\">\\(x^2\\)</span>");
    }

    #[test]
    fn test_emit_math_inline_mathml_raw() {
        let source = "<math><mi>x</mi></math>";
        let math = Node::new("math_inline")
            .prop("math:format", "mathml")
            .prop("math:source", source);
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(vec![math]));
        let output = emit_str(&doc);
        assert_eq!(output, source);
    }

    #[test]
    fn test_pretty_print_nested() {
        // Build a nested structure: blockquote with paragraphs
        let doc = html(|d| d.blockquote(|bq| bq.p(|p| p.text("first")).p(|p| p.text("second"))));

        let options = EmitOptions {
            pretty: true,
            ..Default::default()
        };
        let result = emit_with_options(&doc, &options).unwrap();
        let output = String::from_utf8(result.value).unwrap();

        // Should have proper nesting with increased indentation
        assert!(output.contains('\n'));
        assert!(output.contains("  <p>"));
    }
}

/// Type-safe HTML document builder, used only by this module's own tests to
/// construct rescribe `Document`s without hand-writing `Node` trees.
///
/// This is test-only scaffolding (ported from the legacy
/// `rescribe-write-html` crate's `builder` module, which was public API
/// there but had no consumers outside its own tests — see git history);
/// it is not part of this crate's public surface.
#[cfg(test)]
mod builder {
    use rescribe_core::{Document, Node};
    use rescribe_std::{node, prop};

    /// Build an HTML document with type-safe structure.
    pub fn html<F>(f: F) -> Document
    where
        F: FnOnce(HtmlBuilder) -> HtmlBuilder,
    {
        let builder = f(HtmlBuilder::new());
        Document::new().with_content(builder.build())
    }

    /// Builder for HTML document structure.
    #[derive(Default)]
    pub struct HtmlBuilder {
        children: Vec<Node>,
    }

    impl HtmlBuilder {
        fn new() -> Self {
            Self::default()
        }

        /// Add an h2 heading.
        pub fn h2<F>(mut self, f: F) -> Self
        where
            F: FnOnce(HtmlInline) -> HtmlInline,
        {
            let inner = f(HtmlInline::new());
            self.children.push(
                Node::new(node::HEADING)
                    .prop(prop::LEVEL, 2i64)
                    .children(inner.children),
            );
            self
        }

        /// Add a paragraph.
        pub fn p<F>(mut self, f: F) -> Self
        where
            F: FnOnce(HtmlInline) -> HtmlInline,
        {
            let inner = f(HtmlInline::new());
            self.children
                .push(Node::new(node::PARAGRAPH).children(inner.children));
            self
        }

        /// Add an unordered list.
        pub fn ul<F>(mut self, f: F) -> Self
        where
            F: FnOnce(HtmlList) -> HtmlList,
        {
            let list = f(HtmlList::new());
            self.children.push(
                Node::new(node::LIST)
                    .prop(prop::ORDERED, false)
                    .children(list.items),
            );
            self
        }

        /// Add a blockquote.
        pub fn blockquote<F>(mut self, f: F) -> Self
        where
            F: FnOnce(HtmlBuilder) -> HtmlBuilder,
        {
            let inner = f(HtmlBuilder::new());
            self.children
                .push(Node::new(node::BLOCKQUOTE).children(inner.children));
            self
        }

        /// Add a code block with language class.
        pub fn pre_lang(mut self, language: impl Into<String>, code: impl Into<String>) -> Self {
            self.children.push(
                Node::new(node::CODE_BLOCK)
                    .prop(prop::LANGUAGE, language.into())
                    .prop(prop::CONTENT, code.into()),
            );
            self
        }

        fn build(self) -> Node {
            Node::new(node::DOCUMENT).children(self.children)
        }
    }

    /// Builder for HTML inline content.
    #[derive(Default)]
    pub struct HtmlInline {
        children: Vec<Node>,
    }

    impl HtmlInline {
        fn new() -> Self {
            Self::default()
        }

        /// Add plain text.
        pub fn text(mut self, content: impl Into<String>) -> Self {
            self.children
                .push(Node::new(node::TEXT).prop(prop::CONTENT, content.into()));
            self
        }

        /// Add emphasized text (<em>).
        pub fn em<F>(mut self, f: F) -> Self
        where
            F: FnOnce(HtmlInline) -> HtmlInline,
        {
            let inner = f(HtmlInline::new());
            self.children
                .push(Node::new(node::EMPHASIS).children(inner.children));
            self
        }

        /// Add a link (<a>).
        pub fn a<F>(mut self, href: impl Into<String>, f: F) -> Self
        where
            F: FnOnce(HtmlInline) -> HtmlInline,
        {
            let inner = f(HtmlInline::new());
            self.children.push(
                Node::new(node::LINK)
                    .prop(prop::URL, href.into())
                    .children(inner.children),
            );
            self
        }

        /// Add an image (<img>).
        pub fn img(mut self, src: impl Into<String>, alt: impl Into<String>) -> Self {
            self.children.push(
                Node::new(node::IMAGE)
                    .prop(prop::URL, src.into())
                    .prop(prop::ALT, alt.into()),
            );
            self
        }
    }

    /// Builder for HTML lists.
    #[derive(Default)]
    pub struct HtmlList {
        items: Vec<Node>,
    }

    impl HtmlList {
        fn new() -> Self {
            Self::default()
        }

        /// Add a list item with inline content.
        pub fn li<F>(mut self, f: F) -> Self
        where
            F: FnOnce(HtmlInline) -> HtmlInline,
        {
            let inline = f(HtmlInline::new());
            let item = Node::new(node::LIST_ITEM)
                .children(vec![Node::new(node::PARAGRAPH).children(inline.children)]);
            self.items.push(item);
            self
        }
    }
}
