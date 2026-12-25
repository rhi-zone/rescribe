//! HTML → `rescribe::Document`.
//!
//! Translates `crate::HtmlDoc` (produced by `crate::parse::parse`, wrapping
//! html5ever) into rescribe's document IR. No HTML parsing happens here.

use crate::Node as HtmlNode;
use crate::ast::Span;
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, ParseError, ParseOptions, PropValue, Properties,
    Resource, ResourceId, ResourceMap, Severity, WarningKind,
};
use rescribe_std::{Node, node, prop};
use std::collections::HashMap;

/// Parse HTML text into a rescribe Document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse HTML with custom options.
pub fn parse_with_options(
    input: &str,
    options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let mut warnings = Vec::new();
    let mut resources = ResourceMap::new();

    let (doc, diagnostics) = crate::parse::parse(input.as_bytes());
    for diagnostic in diagnostics {
        if diagnostic.code == crate::sink::DROPPED {
            warnings
                .push(dropped("html:recovery", diagnostic.message).at(position(diagnostic.span)));
        }
    }

    let metadata = read_metadata(&doc.nodes, &mut warnings);
    let children = convert_nodes(&doc.nodes, &mut warnings, &mut resources, options);

    let root = Node::new(node::DOCUMENT).children(children);
    let mut doc = Document::new().with_content(root).with_metadata(metadata);
    doc.resources = resources;

    Ok(ConversionResult::with_warnings(doc, warnings))
}

/// Lists the `<meta property>` names whose values are under their usual
/// metadata key, so that the writer can restore them.
pub(super) const PROPERTY_NAMES: &str = "html:properties";
/// Prefixes of keys for `<meta>` elements that cannot have their usual key.
pub(super) const NAME_PREFIX: &str = "html:meta:";
pub(super) const PROPERTY_PREFIX: &str = "html:property:";

/// Metadata keys that stand for something other than `<meta name>`. A
/// `<meta>` with such a name gets a prefix.
const RESERVED_KEYS: [&str; 6] = [
    "base",
    "charset",
    "content-type",
    "lang",
    "stylesheet",
    "title",
];

struct MetadataReader<'a> {
    metadata: Properties,
    /// `<meta property>` elements.
    properties: Vec<(String, String)>,
    warnings: &'a mut Vec<FidelityWarning>,
}

impl MetadataReader<'_> {
    /// Add a value that can be repeated: several make a list.
    fn add(&mut self, key: &str, value: String) {
        let value = PropValue::String(value);
        let value = match self.metadata.remove(key) {
            None => value,
            Some(PropValue::List(mut values)) => {
                values.push(value);
                PropValue::List(values)
            }
            Some(first) => PropValue::List(vec![first, value]),
        };
        self.metadata.set(key, value);
    }

    /// Add a value of which the standard uses the first.
    fn add_single(&mut self, key: &str, value: String) {
        match self.metadata.get_str(key) {
            None => self.metadata.set(key, value),
            Some(first) if first == value => {}
            Some(_) => warn_dropped(
                format!("html:{key}"),
                format!("Another {key} dropped: {value}"),
                self.warnings,
            ),
        }
    }

    fn add_named(&mut self, name: &str, value: String) {
        if RESERVED_KEYS.contains(&name) || name.starts_with("og:") || name.starts_with("html:") {
            self.add(&format!("{NAME_PREFIX}{name}"), value);
        } else {
            self.add(name, value);
        }
    }

    fn read(&mut self, node: &HtmlNode) {
        let (tag, attrs) = match node {
            HtmlNode::Element { tag, attrs, .. } => (tag.as_str(), attrs.as_slice()),
            HtmlNode::Doctype {
                name,
                public_id,
                system_id,
                ..
            } => {
                for (key, value, default) in [
                    ("html:doctype-name", name, "html"),
                    ("html:doctype-public", public_id, ""),
                    ("html:doctype-system", system_id, ""),
                ] {
                    if value != default {
                        self.metadata.set(key, value.clone());
                    }
                }
                return;
            }
            _ => return,
        };
        match tag {
            "html" => {
                if let Some(lang) = get_attr(attrs, "lang") {
                    self.add_single("lang", lang);
                }
            }
            "title" => {
                let title = extract_element_text(node);
                if !title.is_empty() {
                    self.add_single("title", title);
                }
            }
            "meta" => {
                if let Some(charset) = get_attr(attrs, "charset") {
                    self.add_single("charset", charset);
                }
                let Some(content) = get_attr(attrs, "content") else {
                    return;
                };
                if get_attr(attrs, "http-equiv")
                    .is_some_and(|v| v.eq_ignore_ascii_case("content-type"))
                {
                    self.add_single("content-type", content.clone());
                }
                if let Some(name) = get_attr(attrs, "name") {
                    self.add_named(&name, content.clone());
                }
                if let Some(property) = get_attr(attrs, "property") {
                    self.properties.push((property, content));
                }
            }
            "link" if is_metadata(tag, attrs) => {
                if let Some(href) = get_attr(attrs, "href") {
                    self.add("stylesheet", href);
                }
            }
            "base" => {
                if let Some(href) = get_attr(attrs, "href") {
                    self.add_single("base", href);
                }
            }
            _ => {}
        }
    }

    /// Add the properties. Those of Open Graph lose their prefix, unless that
    /// name is taken.
    fn finish(mut self) -> Properties {
        let named: Vec<String> = self.metadata.iter().map(|(key, _)| key.clone()).collect();
        let mut property_of_key: HashMap<String, String> = HashMap::new();
        for (property, value) in std::mem::take(&mut self.properties) {
            let short = property.strip_prefix("og:").filter(|s| !s.is_empty());
            let key = short.unwrap_or(&property);
            let is_reserved = key.starts_with("html:")
                || (RESERVED_KEYS.contains(&key) && short != Some("title"));
            let is_taken = named.iter().any(|name| name == key)
                || property_of_key.get(key).is_some_and(|p| *p != property);
            if !is_reserved && !is_taken {
                self.add(key, value);
                property_of_key.insert(key.to_string(), property);
            } else if short.is_some() {
                self.add(&property, value);
            } else {
                self.add(&format!("{PROPERTY_PREFIX}{property}"), value);
            }
        }
        if !property_of_key.is_empty() {
            let mut names: Vec<String> = property_of_key.into_values().collect();
            names.sort();
            let names = names.into_iter().map(PropValue::String).collect();
            self.metadata.set(PROPERTY_NAMES, PropValue::List(names));
        }
        self.metadata
    }
}

fn read_metadata(nodes: &[HtmlNode], warnings: &mut Vec<FidelityWarning>) -> Properties {
    let mut reader = MetadataReader {
        metadata: Properties::new(),
        properties: Vec::new(),
        warnings,
    };
    let mut rest: Vec<&HtmlNode> = nodes.iter().rev().collect();
    while let Some(node) = rest.pop() {
        // An SVG `title` names the drawing.
        if matches!(node.tag(), Some("svg" | "math")) {
            continue;
        }
        reader.read(node);
        rest.extend(node.children().unwrap_or_default().iter().rev());
    }
    reader.finish()
}

/// The text in an element, with `<br>` as a newline.
fn extract_element_text(node: &HtmlNode) -> String {
    let mut text = String::new();
    let mut rest = vec![node];
    while let Some(node) = rest.pop() {
        match node {
            HtmlNode::Text { content, .. } => text.push_str(content),
            HtmlNode::Element { tag, .. } if tag == "br" => text.push('\n'),
            HtmlNode::Element { children, .. } => rest.extend(children.iter().rev()),
            _ => {}
        }
    }
    text
}

/// Note markup inside `<code>` or `<pre>`, whose content is plain text in the
/// document model.
fn warn_flattened(tag: &str, children: &[HtmlNode], warnings: &mut Vec<FidelityWarning>) {
    let is_markup =
        |c: &HtmlNode| matches!(c, HtmlNode::Comment { .. }) || c.tag().is_some_and(|t| t != "br");
    if children.iter().any(is_markup) {
        warn_dropped(
            format!("html:{tag}-markup"),
            format!("Markup inside <{tag}> reduced to its text"),
            warnings,
        );
    }
}

fn dropped(construct: &str, message: String) -> FidelityWarning {
    let kind = WarningKind::UnsupportedNode(construct.to_string());
    FidelityWarning::new(Severity::Minor, kind, message)
}

fn warn_dropped(construct: String, message: String, warnings: &mut Vec<FidelityWarning>) {
    warnings.push(dropped(&construct, message));
}

fn position(span: Span) -> rescribe_core::Span {
    rescribe_core::Span {
        start: span.start,
        end: span.end,
    }
}

/// Apply global HTML attributes (id, class, lang, dir, style) to a node.
fn apply_global_attrs(mut node: Node, attrs: &[(String, String)]) -> Node {
    if let Some(id) = get_attr(attrs, "id") {
        node = node.prop(prop::ID, id);
    }
    if let Some(class) = get_attr(attrs, "class") {
        node = node.prop(prop::CLASSES, class);
    }
    if let Some(lang) = get_attr(attrs, "lang") {
        node = node.prop("html:lang", lang);
    }
    if let Some(dir) = get_attr(attrs, "dir") {
        node = node.prop("html:dir", dir);
    }
    if let Some(style) = get_attr(attrs, "style") {
        node = node.prop("html:style", style);
    }
    node
}

/// Elements nested deeper than this are kept as raw HTML. `Document` is cloned
/// and dropped recursively, so without a limit a small file could overflow the
/// stack.
const MAX_DEPTH: usize = 500;

/// Convert a list of siblings, without recursion.
fn convert_nodes(
    nodes: &[HtmlNode],
    warnings: &mut Vec<FidelityWarning>,
    resources: &mut ResourceMap,
    options: &ParseOptions,
) -> Vec<Node> {
    struct Frame<'a> {
        /// `None` for the outermost list.
        element: Option<(&'a str, &'a [(String, String)])>,
        rest: std::slice::Iter<'a, HtmlNode>,
        done: Vec<Node>,
    }
    let mut stack = vec![Frame {
        element: None,
        rest: nodes.iter(),
        done: Vec::new(),
    }];
    loop {
        let depth = stack.len();
        let Some(frame) = stack.last_mut() else {
            return Vec::new();
        };
        let converted = match frame.rest.next() {
            Some(
                node @ HtmlNode::Element {
                    tag,
                    attrs,
                    children,
                    span,
                    ..
                },
            ) => {
                if let Some(leaf) = convert_leaf(node, tag, attrs, children, warnings) {
                    let mut nodes = Vec::from_iter(leaf);
                    keep_or_report_attrs(&mut nodes, tag, attrs, warnings);
                    nodes
                } else if depth > MAX_DEPTH && !children.is_empty() {
                    let message =
                        format!("<{tag}> kept as raw HTML: nested more than {MAX_DEPTH} deep");
                    warnings.push(dropped("html:nesting", message).at(position(*span)));
                    let kind = if is_block_element(tag) {
                        node::RAW_BLOCK
                    } else {
                        node::RAW_INLINE
                    };
                    vec![raw_html(kind, node)]
                } else {
                    stack.push(Frame {
                        element: Some((tag, attrs)),
                        rest: children.iter(),
                        done: Vec::new(),
                    });
                    continue;
                }
            }
            Some(HtmlNode::Text { content, .. }) => {
                vec![Node::new(node::TEXT).prop(prop::CONTENT, content.clone())]
            }
            Some(node @ (HtmlNode::Comment { .. } | HtmlNode::Raw { .. })) => {
                vec![raw_html(node::RAW_INLINE, node)]
            }
            // Read by `read_metadata`.
            Some(HtmlNode::Doctype { .. }) => vec![],
            None => {
                let element = frame.element;
                let done = std::mem::take(&mut frame.done);
                stack.pop();
                let Some((tag, attrs)) = element else {
                    return tidy_text(done, Whitespace::SeparatesInline);
                };
                let children = tidy_text(done, whitespace_in(tag));
                let mut nodes =
                    convert_container(tag, attrs, children, warnings, resources, options);
                keep_or_report_attrs(&mut nodes, tag, attrs, warnings);
                nodes
            }
        };
        if let Some(parent) = stack.last_mut() {
            parent.done.extend(converted);
        }
    }
}

/// Attributes without a property of their own are kept as
/// `html:attr:{name}`; elements that become no node have theirs reported.
fn keep_or_report_attrs(
    nodes: &mut [Node],
    tag: &str,
    attrs: &[(String, String)],
    warnings: &mut Vec<FidelityWarning>,
) {
    match tag {
        // Verbatim in the node's source.
        "math" | "svg" => {}
        // Reported as dropped with their content.
        "script" | "style" => {}
        "meta" | "link" | "base" if !is_metadata(tag, attrs) => {
            warn_dropped(format!("html:{tag}"), format!("<{tag}> dropped"), warnings);
        }
        "html" | "body" | "head" | "title" | "meta" | "link" | "base" => {
            for (name, _) in attrs {
                let has = |name| get_attr(attrs, name).is_some();
                let is_content_type = get_attr(attrs, "http-equiv")
                    .is_some_and(|v| v.eq_ignore_ascii_case("content-type"));
                let is_read = match (tag, name.as_str()) {
                    ("html", "lang")
                    | ("meta", "charset")
                    | ("link", "href" | "rel")
                    | ("base", "href") => true,
                    ("meta", "name" | "property") => has("content"),
                    ("meta", "http-equiv") => is_content_type && has("content"),
                    ("meta", "content") => is_content_type || has("name") || has("property"),
                    _ => false,
                };
                if !is_read {
                    warn_attr(tag, name, warnings);
                }
            }
        }
        "colgroup" | "col" => {
            if !attrs.is_empty() {
                warn_dropped(
                    format!("html:{tag}"),
                    format!("<{tag}> attributes dropped"),
                    warnings,
                );
            }
        }
        _ => {
            if let [node] = nodes {
                keep_attrs(node, tag, attrs, warnings);
            }
        }
    }
}

/// Whether [`read_metadata`] reads the element.
fn is_metadata(tag: &str, attrs: &[(String, String)]) -> bool {
    let has = |name| get_attr(attrs, name).is_some();
    match tag {
        "meta" => {
            has("charset")
                || (has("content")
                    && (has("name")
                        || has("property")
                        || get_attr(attrs, "http-equiv")
                            .is_some_and(|v| v.eq_ignore_ascii_case("content-type"))))
        }
        "link" => has("href") && get_attr(attrs, "rel").as_deref() == Some("stylesheet"),
        _ => has("href"),
    }
}

fn warn_attr(tag: &str, name: &str, warnings: &mut Vec<FidelityWarning>) {
    warn_dropped(
        format!("html:{tag}@{name}"),
        format!("Attribute {name} of <{tag}> dropped"),
        warnings,
    );
}

fn keep_attrs(
    node: &mut Node,
    tag: &str,
    attrs: &[(String, String)],
    warnings: &mut Vec<FidelityWarning>,
) {
    // Elements that share a node kind with a more common one.
    if matches!(tag, "b" | "i" | "s" | "strike") {
        node.props.set("html:tag", tag.to_string());
    }
    let kind = node.kind.as_str().to_string();
    for (name, value) in attrs {
        let property = match name.as_str() {
            // The writer generates these from the label.
            "id" if kind == node::FOOTNOTE_DEF => continue,
            "class" if kind == node::FOOTNOTE_DEF && value == "footnote" => continue,
            "class" if kind == node::FOOTNOTE_REF && value == "footnote-ref" => continue,
            "class" if kind == node::FOOTNOTE_DEF || kind == node::FOOTNOTE_REF => {
                warn_attr(tag, name, warnings);
                continue;
            }
            "id" => prop::ID.to_string(),
            "class" => prop::CLASSES.to_string(),
            "lang" | "dir" | "style" => format!("html:{name}"),
            "href" if kind == node::LINK => continue,
            "src" | "alt" if kind == node::IMAGE => continue,
            "title" if kind == node::LINK || kind == node::IMAGE || tag == "abbr" => continue,
            // Set unless the value is not a number.
            "start" if node.props.contains(prop::START) => continue,
            "colspan" if node.props.contains(prop::COLSPAN) => continue,
            "rowspan" if node.props.contains(prop::ROWSPAN) => continue,
            _ => format!("html:attr:{name}"),
        };
        node.props.set(property, value.clone());
    }
}

/// Convert an element whose content is not converted as nodes. `None` for all
/// others; `Some(None)` if it is dropped.
fn convert_leaf(
    element: &HtmlNode,
    tag: &str,
    attrs: &[(String, String)],
    children_nodes: &[HtmlNode],
    warnings: &mut Vec<FidelityWarning>,
) -> Option<Option<Node>> {
    let node = match tag {
        "math" => convert_mathml(element, attrs),
        "svg" => raw_html(node::RAW_INLINE, element),
        "script" | "style" => {
            warn_dropped(format!("html:{tag}"), format!("<{tag}> dropped"), warnings);
            return Some(None);
        }
        "pre" => {
            let code = match children_nodes {
                [code] if code.tag() == Some("code") => Some(code),
                _ => None,
            };
            let content_nodes = code.and_then(|c| c.children()).unwrap_or(children_nodes);
            warn_flattened(tag, content_nodes, warnings);
            let content: String = children_nodes.iter().map(extract_element_text).collect();
            let mut node = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content);
            let language = children_nodes
                .iter()
                .filter(|c| c.tag() == Some("code"))
                .filter_map(|c| c.get_attr("class"))
                .flat_map(str::split_whitespace)
                .find_map(|class| class.strip_prefix("language-"));
            let code_attrs = code.and_then(|c| c.attrs()).unwrap_or_default();
            for (name, value) in code_attrs {
                let is_language = name == "class" && value.strip_prefix("language-") == language;
                if !is_language {
                    warn_attr("code", name, warnings);
                }
            }
            if let Some(language) = language {
                node = node.prop(prop::LANGUAGE, language.to_string());
            }
            node
        }
        "code" => {
            warn_flattened(tag, children_nodes, warnings);
            let content: String = children_nodes.iter().map(extract_element_text).collect();
            let mut code = Node::new(node::CODE).prop(prop::CONTENT, content);
            if let Some(class) = get_attr(attrs, "class") {
                code = code.prop(prop::CLASSES, class);
            }
            code
        }
        _ => return None,
    };
    Some(Some(node))
}

fn convert_container(
    tag: &str,
    attrs: &[(String, String)],
    mut children: Vec<Node>,
    warnings: &mut Vec<FidelityWarning>,
    resources: &mut ResourceMap,
    options: &ParseOptions,
) -> Vec<Node> {
    let node = match tag {
        "html" | "body" => return children,

        // `read_metadata` reads the elements that become no node here.
        "head" | "colgroup" => {
            for child in &children {
                warn_dropped(
                    format!("html:{tag}"),
                    format!("Content of <{tag}> dropped: {}", child.kind.as_str()),
                    warnings,
                );
            }
            return vec![];
        }
        "meta" | "link" | "title" | "base" | "col" => return vec![],

        "p" => apply_global_attrs(Node::new(node::PARAGRAPH).children(children), attrs),

        "h1" => apply_global_attrs(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 1i64)
                .children(children),
            attrs,
        ),
        "h2" => apply_global_attrs(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 2i64)
                .children(children),
            attrs,
        ),
        "h3" => apply_global_attrs(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 3i64)
                .children(children),
            attrs,
        ),
        "h4" => apply_global_attrs(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 4i64)
                .children(children),
            attrs,
        ),
        "h5" => apply_global_attrs(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 5i64)
                .children(children),
            attrs,
        ),
        "h6" => apply_global_attrs(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 6i64)
                .children(children),
            attrs,
        ),

        "blockquote" => apply_global_attrs(Node::new(node::BLOCKQUOTE).children(children), attrs),

        "ul" => apply_global_attrs(
            Node::new(node::LIST)
                .prop(prop::ORDERED, false)
                .children(children),
            attrs,
        ),

        "ol" => {
            let mut list = Node::new(node::LIST).prop(prop::ORDERED, true);
            if let Some(start) = get_attr(attrs, "start")
                && let Ok(n) = start.parse::<i64>()
            {
                list = list.prop(prop::START, n);
            }
            apply_global_attrs(list.children(children), attrs)
        }

        "li" => apply_global_attrs(Node::new(node::LIST_ITEM).children(children), attrs),

        "dl" => Node::new(node::DEFINITION_LIST).children(children),
        "dt" => Node::new(node::DEFINITION_TERM).children(children),
        "dd" => Node::new(node::DEFINITION_DESC).children(children),

        "table" => Node::new(node::TABLE).children(children),
        "thead" => Node::new(node::TABLE_HEAD).children(children),
        "tbody" => Node::new(node::TABLE_BODY).children(children),
        "tfoot" => Node::new(node::TABLE_FOOT).children(children),
        "tr" => Node::new(node::TABLE_ROW).children(children),
        "th" => {
            let mut cell = Node::new(node::TABLE_HEADER).children(children);
            if let Some(colspan) = get_attr(attrs, "colspan")
                && let Ok(n) = colspan.parse::<i64>()
            {
                cell = cell.prop(prop::COLSPAN, n);
            }
            if let Some(rowspan) = get_attr(attrs, "rowspan")
                && let Ok(n) = rowspan.parse::<i64>()
            {
                cell = cell.prop(prop::ROWSPAN, n);
            }
            cell
        }
        "td" => {
            let mut cell = Node::new(node::TABLE_CELL).children(children);
            if let Some(colspan) = get_attr(attrs, "colspan")
                && let Ok(n) = colspan.parse::<i64>()
            {
                cell = cell.prop(prop::COLSPAN, n);
            }
            if let Some(rowspan) = get_attr(attrs, "rowspan")
                && let Ok(n) = rowspan.parse::<i64>()
            {
                cell = cell.prop(prop::ROWSPAN, n);
            }
            cell
        }

        "figure" => Node::new(node::FIGURE).children(children),
        "figcaption" | "caption" => Node::new(node::CAPTION).children(children),

        "hr" => Node::new(node::HORIZONTAL_RULE),

        // Footnote definition convention (see the writer's
        // convert_footnote_def): `<div id="fn-{label}" class="footnote">`
        // wrapping a `<sup class="footnote-label">` marker, a
        // `<span class="footnote-content">` holding the real content, and a
        // `<a class="footnote-back">` backlink. The marker and backlink are
        // regenerated from the label on write. With anything else in it, it
        // stays an ordinary div.
        "div"
            if has_class(attrs, "footnote")
                && get_attr(attrs, "id")
                    .as_deref()
                    .is_some_and(|id| id.starts_with("fn-")) =>
        {
            if let Some(label) =
                get_attr(attrs, "id").and_then(|id| id.strip_prefix("fn-").map(str::to_string))
            {
                let is = |c: &Node, kind: &str, class: &str| {
                    c.kind.as_str() == kind && c.props.get_str(prop::CLASSES) == Some(class)
                };
                let is_content = |c: &Node| is(c, node::SPAN, "footnote-content");
                let is_generated = |c: &Node| {
                    is(c, node::SUPERSCRIPT, "footnote-label")
                        || is(c, node::LINK, "footnote-back")
                        || (c.kind.as_str() == node::TEXT
                            && c.props
                                .get_str(prop::CONTENT)
                                .is_some_and(|t| t.trim().is_empty()))
                };
                let follows_convention = children.iter().filter(|c| is_content(c)).count() == 1
                    && children.iter().all(|c| is_content(c) || is_generated(c));
                match children
                    .iter()
                    .position(|c| follows_convention && is_content(c))
                {
                    Some(content) => Node::new(node::FOOTNOTE_DEF)
                        .prop(prop::LABEL, label)
                        .children(children.swap_remove(content).children),
                    None => apply_global_attrs(Node::new(node::DIV).children(children), attrs),
                }
            } else {
                apply_global_attrs(Node::new(node::DIV).children(children), attrs)
            }
        }

        // Generic block container — no html:tag prop (it IS a div).
        "div" => apply_global_attrs(Node::new(node::DIV).children(children), attrs),

        // Semantic HTML5 section-like elements: preserved as div with html:tag.
        "section" | "article" | "main" | "aside" | "nav" | "header" | "footer" | "address" => {
            apply_global_attrs(
                Node::new(node::DIV)
                    .prop("html:tag", tag.to_string())
                    .children(children),
                attrs,
            )
        }

        // Interactive/disclosure elements.
        "details" | "summary" => apply_global_attrs(
            Node::new(node::DIV)
                .prop("html:tag", tag.to_string())
                .children(children),
            attrs,
        ),

        "em" | "i" => Node::new(node::EMPHASIS).children(children),
        "strong" | "b" => Node::new(node::STRONG).children(children),
        "s" | "strike" | "del" => Node::new(node::STRIKEOUT).children(children),
        "u" => Node::new(node::UNDERLINE).children(children),
        // <ins> is "inserted text" (tracked change), not just underline.
        "ins" => apply_global_attrs(
            Node::new(node::SPAN)
                .prop("html:tag", "ins")
                .children(children),
            attrs,
        ),
        "sub" => Node::new(node::SUBSCRIPT).children(children),

        // Footnote reference convention (see the writer's
        // convert_footnote_ref): `<sup class="footnote-ref"><a href="#fn-{label}">…</a></sup>`.
        // Recognize it structurally and reconstruct footnote_ref; the label
        // is derived from the href, not any id attribute, so hand-authored
        // markup without an `id` still round-trips.
        "sup" if has_class(attrs, "footnote-ref") => match children.as_slice() {
            [link] if link.kind.as_str() == node::LINK => {
                match link
                    .props
                    .get_str(prop::URL)
                    .and_then(|u| u.strip_prefix("#fn-"))
                {
                    Some(label) => {
                        for (key, _) in link.props.iter() {
                            if key != prop::URL && key != prop::ID {
                                let name = key.rsplit(':').next().unwrap_or(key);
                                warn_attr("a", name, warnings);
                            }
                        }
                        Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.to_string())
                    }
                    None => Node::new(node::SUPERSCRIPT).children(children),
                }
            }
            _ => Node::new(node::SUPERSCRIPT).children(children),
        },

        "sup" => Node::new(node::SUPERSCRIPT).children(children),

        "a" => {
            let mut link = Node::new(node::LINK).children(children);
            if let Some(href) = get_attr(attrs, "href") {
                link = link.prop(prop::URL, href);
            }
            if let Some(title) = get_attr(attrs, "title") {
                link = link.prop(prop::TITLE, title);
            }
            link
        }

        "img" => {
            let mut img = Node::new(node::IMAGE);
            if let Some(src) = get_attr(attrs, "src") {
                if options.embed_resources {
                    if let Some((mime_type, data)) = parse_data_uri(&src) {
                        let resource = Resource::new(mime_type, data);
                        let id = ResourceId::new();
                        resources.insert(id.clone(), resource);
                        img = img.prop(prop::RESOURCE_ID, id.as_str().to_string());
                    } else {
                        img = img.prop(prop::URL, src);
                    }
                } else {
                    img = img.prop(prop::URL, src);
                }
            }
            if let Some(alt) = get_attr(attrs, "alt") {
                img = img.prop(prop::ALT, alt);
            }
            if let Some(title) = get_attr(attrs, "title") {
                img = img.prop(prop::TITLE, title);
            }
            img
        }

        "br" => Node::new(node::LINE_BREAK),

        "span" => apply_global_attrs(Node::new(node::SPAN).children(children), attrs),

        "q" => Node::new(node::QUOTED)
            .prop(prop::QUOTE_TYPE, "double")
            .children(children),

        "small" => Node::new(node::SMALL_CAPS).children(children),

        // Semantic annotation elements — preserved as span with html:tag.
        "abbr" => {
            let mut span = Node::new(node::SPAN)
                .prop("html:tag", "abbr")
                .children(children);
            if let Some(title) = get_attr(attrs, "title") {
                span = span.prop(prop::TITLE, title);
            }
            apply_global_attrs(span, attrs)
        }

        "mark" | "kbd" | "var" | "samp" | "cite" => apply_global_attrs(
            Node::new(node::SPAN)
                .prop("html:tag", tag.to_string())
                .children(children),
            attrs,
        ),

        _ => {
            warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedNode(format!("html:{}", tag)),
                format!("Unknown HTML element: {}", tag),
            ));

            let kind = if is_block_element(tag) {
                node::DIV
            } else {
                node::SPAN
            };
            apply_global_attrs(
                Node::new(kind)
                    .prop("html:tag", tag.to_string())
                    .children(children),
                attrs,
            )
        }
    };

    vec![node]
}

/// Convert a `<math>` element to a math_inline/math_display node.
///
/// Full structural modeling into rescribe's `math:*` node kinds is a large
/// undertaking (MathML has its own presentation/content element vocabulary);
/// per CLAUDE.md's raw-preservation pattern, the element is captured verbatim
/// (including its own attributes, e.g. `xmlns`) so the writer can re-emit it
/// byte-for-byte. `display="block"` maps to math_display, anything else
/// (including absent) to math_inline, matching MathML/CSS semantics.
fn convert_mathml(element: &HtmlNode, attrs: &[(String, String)]) -> Node {
    let kind = if get_attr(attrs, "display").as_deref() == Some("block") {
        "math_display"
    } else {
        "math_inline"
    };
    Node::new(kind)
        .prop("math:format", "mathml")
        .prop("math:source", source_of(element))
}

fn source_of(node: &HtmlNode) -> String {
    let source = crate::emit_fragment(std::slice::from_ref(node));
    String::from_utf8(source).unwrap_or_default()
}

fn raw_html(kind: &str, node: &HtmlNode) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, "html")
        .prop(prop::CONTENT, source_of(node))
}

/// Get an attribute value by name.
fn get_attr(attrs: &[(String, String)], name: &str) -> Option<String> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.to_string())
}

/// Check whether an element's `class` attribute contains a given class name.
fn has_class(attrs: &[(String, String)], class: &str) -> bool {
    get_attr(attrs, "class").is_some_and(|classes| classes.split_whitespace().any(|c| c == class))
}

// ── Shared reader utilities ─────────────────────────────────────────────────

/// Parse a data URI into mime type and data.
fn parse_data_uri(uri: &str) -> Option<(String, Vec<u8>)> {
    let uri = uri.strip_prefix("data:")?;
    let (header, data) = uri.split_once(',')?;

    let is_base64 = header.ends_with(";base64");
    let mime_type = if is_base64 {
        header
            .strip_suffix(";base64")
            .unwrap_or("application/octet-stream")
    } else if header.is_empty() {
        "text/plain;charset=US-ASCII"
    } else {
        header
    };

    let decoded = if is_base64 {
        base64_decode(data)?
    } else {
        percent_decode(data)
    };

    Some((mime_type.to_string(), decoded))
}

/// Simple base64 decoder.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let input: Vec<u8> = input
        .bytes()
        .filter(|&b| b != b'\n' && b != b'\r' && b != b' ')
        .collect();
    let mut output = Vec::with_capacity(input.len() * 3 / 4);

    for chunk in input.chunks(4) {
        let mut buf = [0u8; 4];
        let mut len = 0;

        for (i, &byte) in chunk.iter().enumerate() {
            if byte == b'=' {
                break;
            }
            buf[i] = ALPHABET.iter().position(|&c| c == byte)? as u8;
            len = i + 1;
        }

        if len >= 2 {
            output.push((buf[0] << 2) | (buf[1] >> 4));
        }
        if len >= 3 {
            output.push((buf[1] << 4) | (buf[2] >> 2));
        }
        if len >= 4 {
            output.push((buf[2] << 6) | buf[3]);
        }
    }

    Some(output)
}

/// Simple percent-decoding for data URIs.
fn percent_decode(input: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len());
    let mut chars = input.bytes().peekable();

    while let Some(byte) = chars.next() {
        if byte == b'%' {
            let high = chars.next().and_then(|c| (c as char).to_digit(16));
            let low = chars.next().and_then(|c| (c as char).to_digit(16));
            if let (Some(h), Some(l)) = (high, low) {
                output.push((h * 16 + l) as u8);
            }
        } else {
            output.push(byte);
        }
    }

    output
}

/// Check if an element is a block-level element.
fn is_block_element(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "canvas"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "noscript"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tfoot"
            | "ul"
            | "video"
    )
}

/// What white space means among the children of an element.
#[derive(Clone, Copy, PartialEq)]
enum Whitespace {
    /// Only what separates two pieces of inline content counts.
    SeparatesInline,
    /// So does white space that is the only content.
    CanBeContent,
    /// All of it counts.
    IsContent,
}

fn whitespace_in(tag: &str) -> Whitespace {
    match tag {
        "html" | "head" | "body" | "ul" | "ol" | "dl" | "table" | "thead" | "tbody" | "tfoot"
        | "tr" | "colgroup" | "select" | "optgroup" | "datalist" | "picture" | "video"
        | "audio" | "frameset" => Whitespace::SeparatesInline,
        "a" | "abbr" | "b" | "bdi" | "bdo" | "big" | "cite" | "data" | "del" | "dfn" | "em"
        | "font" | "i" | "ins" | "kbd" | "label" | "mark" | "nobr" | "q" | "s" | "samp"
        | "small" | "span" | "strike" | "strong" | "sub" | "sup" | "time" | "tt" | "u" | "var" => {
            Whitespace::IsContent
        }
        _ => Whitespace::CanBeContent,
    }
}

/// Merge adjacent text nodes, and drop white space that only formats the
/// source.
fn tidy_text(nodes: Vec<Node>, whitespace: Whitespace) -> Vec<Node> {
    let mut merged: Vec<(Node, Option<String>)> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let text = (node.kind.as_str() == node::TEXT)
            .then(|| node.props.get_str(prop::CONTENT).unwrap_or("").to_string());
        match (merged.last_mut(), text) {
            (Some((_, Some(previous))), Some(text)) => previous.push_str(&text),
            (_, text) => merged.push((node, text)),
        }
    }
    let keeps_all = whitespace == Whitespace::IsContent
        || (whitespace == Whitespace::CanBeContent && merged.len() == 1);
    let inline: Vec<bool> = merged.iter().map(|(n, _)| is_inline(n)).collect();
    let is_inline_at = |i: Option<usize>| i.and_then(|i| inline.get(i)) == Some(&true);
    merged
        .into_iter()
        .enumerate()
        .filter_map(|(i, (node, text))| match text {
            None => Some(node),
            Some(text)
                if !keeps_all
                    && text
                        .trim_matches(|c: char| c.is_ascii_whitespace())
                        .is_empty()
                    && !(is_inline_at(i.checked_sub(1)) && is_inline_at(Some(i + 1))) =>
            {
                None
            }
            Some(text) => Some(node.prop(prop::CONTENT, text)),
        })
        .collect()
}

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
            | node::CODE
            | node::LINK
            | node::IMAGE
            | node::SPAN
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | node::SMALL_CAPS
            | node::QUOTED
            | "math_inline"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_core::ResourceId;

    fn root_children(doc: &Document) -> &[Node] {
        &doc.content.children
    }

    #[test]
    fn attributes_survive_a_round_trip() {
        for html in [
            "<p id=\"a\" class=\"b\" data-x=\"1\">t</p>",
            "<p><a href=\"u\" title=\"t\" class=\"c\" rel=\"nofollow\" target=\"_blank\">t</a></p>",
            "<p><i class=\"c\">a</i> <b id=\"b\">b</b> <em lang=\"fr\">c</em> <strike>d</strike></p>",
            "<p><img src=\"u\" alt=\"a\" class=\"c\" height=\"2\" width=\"1\"></p>",
            "<table class=\"t\"><tbody><tr id=\"r\"><td colspan=\"2\" headers=\"h\">x</td></tr></tbody></table>",
            "<details open=\"\"><summary>s</summary></details>",
            "<ol start=\"3\" type=\"a\"><li value=\"7\">x</li></ol>",
            "<p><input name=\"n\" type=\"text\"><button disabled=\"\">b</button></p>",
            "<pre id=\"p\"><code class=\"language-c\">x</code></pre>",
            "<table><caption id=\"c\">t</caption><tbody><tr><td rowspan=\"0\">x</td></tr></tbody></table>",
        ] {
            let doc = parse(html).unwrap().value;
            let written = crate::rescribe::emit(&doc).unwrap();
            assert!(written.warnings.is_empty(), "{:?}", written.warnings);
            assert_eq!(String::from_utf8(written.value).unwrap(), html);
        }
    }

    #[test]
    fn svg_title_is_not_the_document_title() {
        for html in [
            "<title>Page</title><p>x <svg><title>Icon</title></svg>",
            "<p>x <svg><title>Icon</title></svg><title>Page</title>",
        ] {
            let result = parse(html).unwrap();
            assert_eq!(result.value.metadata.get_str("title"), Some("Page"));
            assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        }
        let doc = parse("<svg><title>Icon</title></svg>").unwrap().value;
        assert!(!doc.metadata.contains("title"));
    }

    #[test]
    fn repeated_metadata_is_kept_or_reported() {
        let result = parse(
            "<title>A</title><title>B</title>\
             <meta name=author content=x><meta name=author content=y>\
             <meta property=og:title content=C><meta property=og:image content=i>\
             <meta name=lang content=z>\
             <link rel=stylesheet href=1><link rel=stylesheet href=2>",
        )
        .unwrap();
        let metadata = &result.value.metadata;
        let list = |a: &str, b: &str| Some(PropValue::List(vec![a.into(), b.into()]));
        assert_eq!(metadata.get_str("title"), Some("A"));
        assert_eq!(metadata.get("author").cloned(), list("x", "y"));
        assert_eq!(metadata.get("stylesheet").cloned(), list("1", "2"));
        assert_eq!(metadata.get_str("og:title"), Some("C"));
        assert_eq!(metadata.get_str("image"), Some("i"));
        assert_eq!(metadata.get_str("html:meta:lang"), Some("z"));
        assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    }

    #[test]
    fn loss_in_error_recovery_is_reported() {
        for (html, count) in [
            ("<frameset>lost text</frameset>", 1),
            ("<div><tr><td>x</td></tr></div>", 2),
            ("<select><div>a</div></select>", 1),
            ("<p a=1 a=2>x", 1),
            ("<p>keep</p><a href=\"u>the rest</a><p>gone</p>", 1),
            ("<div><title>T</title><frameset></frameset>", 1),
            ("<p>a\0b</p x=1>", 2),
            ("<p>a</p></div><b>b</b>", 0),
        ] {
            // Every one says where.
            let reported = parse(html)
                .unwrap()
                .warnings
                .iter()
                .filter(|w| {
                    matches!(&w.kind, WarningKind::UnsupportedNode(k) if k == "html:recovery")
                        && w.span.is_some()
                })
                .count();
            assert_eq!(reported, count, "{html}");
        }
    }

    #[test]
    fn deep_nesting_is_kept_as_raw_html() {
        let content = "<p>one</p><p>two</p><table><tbody><tr><td>c</td></tr></tbody></table>";
        for depth in [600, 100_000] {
            let html = format!(
                "{}{content}{}",
                "<div>".repeat(depth),
                "</div>".repeat(depth)
            );
            let result = parse(&html).unwrap();
            assert_eq!(result.warnings.len(), 1);
            assert!(result.warnings[0].span.is_some());
            let mut levels = 0;
            let mut node = &result.value.content;
            while node.children[0].kind.as_str() == node::DIV {
                node = &node.children[0];
                levels += 1;
            }
            // `html` and `body` are levels too.
            assert_eq!(levels, MAX_DEPTH - 2);
            assert_eq!(node.children[0].kind.as_str(), node::RAW_BLOCK);
            let written = crate::rescribe::emit(&result.value).unwrap().value;
            assert!(written == html.as_bytes(), "{depth} levels");
        }

        let svg = format!("<svg>{}</svg>", "<g>".repeat(100_000));
        assert_eq!(parse(&svg).unwrap().value.content.children.len(), 1);
    }

    #[test]
    fn white_space_and_comments_survive() {
        for html in [
            "<p><em>a</em><span> </span><em>b</em></p>",
            "<p>a<b> </b>b</p>",
            "<p>a<b><i>b</i> </b>c</p>",
            "<div> </div><p> </p>",
            "<!--a--><p>x<!-- b -->y</p><ul><!--c--><li>z</li></ul>",
        ] {
            let result = parse(html).unwrap();
            assert!(result.warnings.is_empty(), "{html}: {:?}", result.warnings);
            let written = crate::rescribe::emit(&result.value).unwrap().value;
            assert_eq!(String::from_utf8(written).unwrap(), html);
        }
        let doc = parse("<ul>\n<li>a</li>\n</ul>\n<table>\n</table>")
            .unwrap()
            .value;
        assert_eq!(doc.content.children[0].children.len(), 1);
        assert!(doc.content.children[1].children.is_empty());
    }

    #[test]
    fn meta_properties_and_names_stay_apart() {
        let metas = [
            "<meta name=\"author\" content=\"d\">",
            "<meta name=\"og:url\" content=\"f\">",
            "<meta property=\"article:author\" content=\"b\">",
            "<meta property=\"author\" content=\"c\">",
            "<meta property=\"og:author\" content=\"e\">",
            "<meta property=\"og:image\" content=\"a\">",
            "<meta property=\"og:title\" content=\"t\">",
        ];
        let input = format!("<head>{}</head><p>x", metas.concat());
        let doc = parse(&input).unwrap().value;
        assert_eq!(doc.metadata.get_str("title"), Some("t"));
        assert_eq!(doc.metadata.get_str("image"), Some("a"));
        let written = crate::rescribe::emit_full_document(&doc).unwrap();
        assert!(written.warnings.is_empty(), "{:?}", written.warnings);
        let html = String::from_utf8(written.value).unwrap();
        for meta in metas {
            assert!(html.contains(meta), "{meta} not in {html}");
        }
        assert!(!html.contains("<title>"), "{html}");
        assert_eq!(html.matches("<meta").count(), metas.len() + 1, "{html}");
        assert_eq!(
            parse(&html).unwrap().value.metadata.get("image"),
            doc.metadata.get("image")
        );
    }

    #[test]
    fn footnote_with_other_content_stays_a_div() {
        let doc = parse(
            "<div id=\"fn-1\" class=\"footnote\">See <span class=\"footnote-content\">a</span></div>",
        )
        .unwrap()
        .value;
        assert_eq!(doc.content.children[0].kind.as_str(), node::DIV);
    }

    #[test]
    fn dropped_attributes_are_reported() {
        for html in [
            "<body class=\"x\"><p>a</p>",
            "<table><col span=\"2\"><tr><td>x</table>",
            "<link rel=\"icon\" href=\"u\"><p>a</p>",
            "<pre><code id=\"x\">a</code></pre>",
            "<pre>a<!--b--></pre>",
            "<head><!--a--></head><p>b",
            "<table><colgroup><!--a--></colgroup></table>",
            "<meta http-equiv=refresh name=a content=b><p>c",
            "<meta charset=utf-8 name=a><p>c",
            "<p><sup class=\"footnote-ref x\"><a href=\"#fn-1\">1</a></sup></p>",
            "<p><sup class=\"footnote-ref\"><a href=\"#fn-1\" role=\"r\">1</a></sup></p>",
        ] {
            assert_eq!(parse(html).unwrap().warnings.len(), 1, "{html}");
        }
    }

    #[test]
    fn whitespace_between_inline_elements_is_kept() {
        let doc = parse("<p>\n<em>a</em> <strong>b</strong>\n</p>")
            .unwrap()
            .value;
        let para = &root_children(&doc)[0];
        assert_eq!(para.children.len(), 3);
        assert_eq!(para.children[1].props.get_str(prop::CONTENT), Some(" "));
    }

    #[test]
    fn pre_keeps_whitespace_between_elements() {
        let doc = parse("<pre><code class=\"hl language-c\"><b>a</b>\n <i>b</i></code></pre>")
            .unwrap()
            .value;
        let pre = &root_children(&doc)[0];
        assert_eq!(pre.props.get_str(prop::CONTENT), Some("a\n b"));
        assert_eq!(pre.props.get_str(prop::LANGUAGE), Some("c"));
    }

    #[test]
    fn test_parse_paragraph() {
        let result = parse("<p>Hello, world!</p>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert!(!children.is_empty());
        let para = &children[0];
        assert_eq!(para.kind.as_str(), node::PARAGRAPH);
    }

    #[test]
    fn test_parse_heading() {
        let result = parse("<h1>Title</h1><h2>Subtitle</h2>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children.len(), 2);
        assert_eq!(children[0].kind.as_str(), node::HEADING);
        assert_eq!(children[0].props.get_int(prop::LEVEL), Some(1));
        assert_eq!(children[1].props.get_int(prop::LEVEL), Some(2));
    }

    #[test]
    fn test_parse_emphasis() {
        let result = parse("<p><em>italic</em> and <strong>bold</strong></p>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);
        let para = &children[0];

        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::EMPHASIS)
        );
        assert!(
            para.children
                .iter()
                .any(|n| n.kind.as_str() == node::STRONG)
        );
    }

    #[test]
    fn test_parse_link() {
        let result = parse(r#"<a href="https://example.com">link</a>"#).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        let link = &children[0];
        assert_eq!(link.kind.as_str(), node::LINK);
        assert_eq!(link.props.get_str(prop::URL), Some("https://example.com"));
    }

    #[test]
    fn test_parse_list() {
        let result = parse("<ul><li>item 1</li><li>item 2</li></ul>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children[0].kind.as_str(), node::LIST);
        assert_eq!(children[0].props.get_bool(prop::ORDERED), Some(false));
        assert_eq!(children[0].children.len(), 2);
    }

    #[test]
    fn test_parse_ordered_list() {
        let result = parse("<ol><li>first</li><li>second</li></ol>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children[0].kind.as_str(), node::LIST);
        assert_eq!(children[0].props.get_bool(prop::ORDERED), Some(true));
    }

    #[test]
    fn test_parse_code_block() {
        let result = parse("<pre><code>fn main() {}</code></pre>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children[0].kind.as_str(), node::CODE_BLOCK);
        assert_eq!(
            children[0].props.get_str(prop::CONTENT),
            Some("fn main() {}")
        );
    }

    #[test]
    fn test_parse_table() {
        let result =
            parse("<table><tr><th>Header</th></tr><tr><td>Cell</td></tr></table>").unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        assert_eq!(children[0].kind.as_str(), node::TABLE);
    }

    #[test]
    fn test_parse_image() {
        let result = parse(r#"<img src="test.png" alt="Test image">"#).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        let img = &children[0];
        assert_eq!(img.kind.as_str(), node::IMAGE);
        assert_eq!(img.props.get_str(prop::URL), Some("test.png"));
        assert_eq!(img.props.get_str(prop::ALT), Some("Test image"));
    }

    #[test]
    fn test_parse_html_metadata() {
        let input = r#"<!DOCTYPE html>
<html>
<head>
    <title>My Page Title</title>
    <meta name="author" content="Jane Doe">
    <meta name="description" content="A test page">
    <meta name="keywords" content="test, html, metadata">
    <meta property="og:image" content="https://example.com/image.png">
</head>
<body>
    <h1>Hello</h1>
    <p>Content here.</p>
</body>
</html>"#;
        let result = parse(input).unwrap();
        let doc = result.value;

        // Check metadata was extracted
        assert_eq!(doc.metadata.get_str("title"), Some("My Page Title"));
        assert_eq!(doc.metadata.get_str("author"), Some("Jane Doe"));
        assert_eq!(doc.metadata.get_str("description"), Some("A test page"));
        assert_eq!(
            doc.metadata.get_str("keywords"),
            Some("test, html, metadata")
        );
        // Open Graph metadata (og: prefix stripped)
        assert_eq!(
            doc.metadata.get_str("image"),
            Some("https://example.com/image.png")
        );

        // Content should still be parsed
        let children = root_children(&doc);
        assert!(!children.is_empty());
    }

    #[test]
    fn test_parse_data_uri_image() {
        // A small 1x1 red PNG as base64
        let data_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
        let input = format!(r#"<p><img src="{}" alt="red pixel"></p>"#, data_uri);

        let options = ParseOptions {
            embed_resources: true,
            ..Default::default()
        };
        let result = parse_with_options(&input, &options).unwrap();
        let doc = result.value;

        // Should have extracted the resource
        assert_eq!(doc.resources.len(), 1);

        // The image node should have a resource_id, not a URL
        let para = &doc.content.children[0];
        let img = &para.children[0];
        assert_eq!(img.kind.as_str(), node::IMAGE);
        assert!(img.props.get_str(prop::RESOURCE_ID).is_some());
        assert!(img.props.get_str(prop::URL).is_none());
        assert_eq!(img.props.get_str(prop::ALT), Some("red pixel"));

        // Resource should have correct mime type
        let resource_id = img.props.get_str(prop::RESOURCE_ID).unwrap();
        let id = ResourceId::from_string(resource_id);
        let resource = doc.resources.get(&id).unwrap();
        assert_eq!(resource.mime_type, "image/png");
    }

    #[test]
    fn test_parse_footnote_convention() {
        let input = concat!(
            "<p>Text.<sup class=\"footnote-ref\"><a href=\"#fn-1\" id=\"fnref-1\">1</a></sup></p>",
            "<div id=\"fn-1\" class=\"footnote\">",
            "<sup class=\"footnote-label\">1</sup>",
            "<span class=\"footnote-content\">A note.</span>",
            "<a href=\"#fnref-1\" class=\"footnote-back\">\u{21a9}</a></div>",
        );
        let result = parse(input).unwrap();
        let doc = result.value;
        let children = root_children(&doc);

        let para = &children[0];
        let footnote_ref = para
            .children
            .iter()
            .find(|n| n.kind.as_str() == node::FOOTNOTE_REF)
            .expect("footnote_ref");
        assert_eq!(footnote_ref.props.get_str(prop::LABEL), Some("1"));

        let footnote_def = children
            .iter()
            .find(|n| n.kind.as_str() == node::FOOTNOTE_DEF)
            .expect("footnote_def");
        assert_eq!(footnote_def.props.get_str(prop::LABEL), Some("1"));
        assert_eq!(footnote_def.children.len(), 1);
        assert_eq!(
            footnote_def.children[0].props.get_str(prop::CONTENT),
            Some("A note.")
        );
    }

    #[test]
    #[cfg(feature = "writer-builder")]
    fn test_footnote_roundtrip() {
        let input = "<p>Text.</p><p>More<sup class=\"footnote-ref\"><a href=\"#fn-1\" id=\"fnref-1\">1</a></sup> text.</p>";
        let doc = parse(input).unwrap().value;
        let output = crate::rescribe::emit(&doc).unwrap().value;
        let html = String::from_utf8(output).unwrap();
        let doc2 = parse(&html).unwrap().value;

        assert_eq!(
            doc.content, doc2.content,
            "footnote ref roundtrip mismatch:\n{html}"
        );
    }

    #[test]
    #[cfg(feature = "writer-builder")]
    fn test_footnote_def_roundtrip() {
        let input = concat!(
            "<div id=\"fn-1\" class=\"footnote\">",
            "<sup class=\"footnote-label\">1</sup>",
            "<span class=\"footnote-content\"><em>A</em> note.</span>",
            "<a href=\"#fnref-1\" class=\"footnote-back\">\u{21a9}</a></div>",
        );
        let doc = parse(input).unwrap().value;
        let children = root_children(&doc);
        assert_eq!(children[0].kind.as_str(), node::FOOTNOTE_DEF);

        let output = crate::rescribe::emit(&doc).unwrap().value;
        let html = String::from_utf8(output).unwrap();
        let doc2 = parse(&html).unwrap().value;
        assert_eq!(
            doc.content, doc2.content,
            "footnote def roundtrip mismatch:\n{html}"
        );
    }

    #[test]
    fn test_parse_mathml_inline() {
        let input = "<p>Area is <math><mi>x</mi><mo>+</mo><mi>y</mi></math>.</p>";
        let result = parse(input).unwrap();
        let doc = result.value;
        let para = &root_children(&doc)[0];

        let math = para
            .children
            .iter()
            .find(|n| n.kind.as_str() == "math_inline")
            .expect("math_inline node");
        assert_eq!(math.props.get_str("math:format"), Some("mathml"));
        assert_eq!(
            math.props.get_str("math:source"),
            Some("<math><mi>x</mi><mo>+</mo><mi>y</mi></math>")
        );
    }

    #[test]
    fn test_parse_mathml_display() {
        let input = "<math display=\"block\"><mi>x</mi></math>";
        let result = parse(input).unwrap();
        let doc = result.value;
        let children = root_children(&doc);
        assert_eq!(children[0].kind.as_str(), "math_display");
        assert_eq!(children[0].props.get_str("math:format"), Some("mathml"));
    }

    #[test]
    #[cfg(feature = "writer-builder")]
    fn test_mathml_roundtrip() {
        let input = "<p>Solve <math><mi>x</mi><mo>=</mo><mn>2</mn></math> for x.</p>";
        let doc = parse(input).unwrap().value;
        let output = crate::rescribe::emit(&doc).unwrap().value;
        let html = String::from_utf8(output).unwrap();
        let doc2 = parse(&html).unwrap().value;
        assert_eq!(
            doc.content, doc2.content,
            "mathml roundtrip mismatch:\n{html}"
        );
    }

    #[test]
    #[cfg(feature = "writer-builder")]
    fn test_data_uri_roundtrip() {
        // A small 1x1 red PNG as base64
        let original_data_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
        let input = format!(r#"<img src="{}" alt="red pixel">"#, original_data_uri);

        // Parse with embed_resources enabled
        let options = ParseOptions {
            embed_resources: true,
            ..Default::default()
        };
        let result = parse_with_options(&input, &options).unwrap();
        let doc = result.value;

        // Emit back to HTML
        let output = crate::rescribe::emit(&doc).unwrap();
        let html = String::from_utf8(output.value).unwrap();

        // Should contain a data URI
        assert!(html.contains("data:image/png;base64,"));
        assert!(html.contains("alt=\"red pixel\""));

        // The base64 data should roundtrip correctly
        assert!(html.contains("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="));
    }
}
