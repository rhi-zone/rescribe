use std::borrow::Cow;

use crate::names::SPACE;
use crate::{Attribute, Diagnostic, JatsDoc, Node as JNode, Parse as _, emit_fragment, parse_str};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, Properties, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

use super::attributes::{self, attr};
use super::elements::{has_inline_content, is_block as is_block_element, is_element_only};
use super::header::{self, ARTICLE, JOURNAL};

/// Elements nested deeper than this are kept as XML, so that converting them, and dropping the
/// result, doesn't overflow the stack.
const MAX_DEPTH: usize = 100;

/// Parse JATS XML into a document.
///
/// The `<journal-meta>` and `<article-meta>` elements become the metadata `jats:journal-meta` and
/// `jats:article-meta`, as XML, and the text of each of their children an entry under its name.
/// `title`, `subtitle`, `author`, `date` and `keywords` have the meaning they have in other
/// formats. [`emit`](super::emit) writes the XML with the changes made to these entries.
///
/// What stands before and after the root element becomes `jats:prolog` and `jats:epilog`.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    convert(parse_str(input))
}

/// Like [`parse`], for XML in any encoding that [`JatsDoc`] can read.
pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
    convert(JatsDoc::parse(input))
}

fn convert(
    (doc, diagnostics): (JatsDoc, Vec<Diagnostic>),
) -> Result<ConversionResult<Document>, ParseError> {
    let mut reader = Reader {
        metadata: Properties::new(),
        warnings: diagnostics
            .into_iter()
            .map(|d| {
                FidelityWarning::new(
                    Severity::Major,
                    WarningKind::FeatureLost("xml-parse-error".to_string()),
                    format!("JATS XML parse error: {}", d.message),
                )
            })
            .collect(),
        parts: Vec::new(),
        groups: 0,
        namespaces: Vec::new(),
        root_namespaces: 0,
    };
    if let Some(standalone) = doc.xml_decl.as_ref().and_then(|d| d.standalone.as_ref()) {
        reader.metadata.set("jats:standalone", standalone.clone());
    }
    let is_element = |n: &JNode| n.name().is_some();
    let root = doc
        .nodes
        .iter()
        .position(is_element)
        .unwrap_or(doc.nodes.len());
    let (before, after) = doc.nodes.split_at(root);
    let (root, after) = after.split_at(after.len().min(1));
    let mut children = reader.outside_root("jats:prolog", before);
    children.extend(reader.children(root, Context::default()));
    children.extend(reader.outside_root("jats:epilog", after));

    let [journal, article] = [JOURNAL, ARTICLE].map(|name| header::kept(&reader.metadata, name));
    for (key, value) in header::describe(journal.as_ref(), article.as_ref()) {
        reader.metadata.set(key, value);
    }
    Ok(ConversionResult::with_warnings(
        Document {
            content: Node::new(node::DOCUMENT).children(children),
            resources: Default::default(),
            metadata: reader.metadata,
            source: None,
        },
        reader.warnings,
    ))
}

/// Where the nodes being converted stand.
#[derive(Clone, Copy, Default)]
pub(super) struct Context<'a> {
    pub(super) parent: &'a str,
    /// How many `<sec>` elements are open.
    pub(super) sec_depth: usize,
    /// How many elements are open.
    pub(super) depth: usize,
    /// Only inline nodes fit here.
    pub(super) inline: bool,
}

pub(super) struct Reader {
    metadata: Properties,
    warnings: Vec<FidelityWarning>,
    /// Which of `<front>`, `<body>` and `<back>` have been read.
    parts: Vec<String>,
    /// Numbers given to the elements that have no node of their own; see [`Reader::next_group`].
    groups: i64,
    /// The `xmlns:*` attributes in scope.
    namespaces: Vec<Attribute<'static>>,
    /// How many of them are the root element's.
    root_namespaces: usize,
}

impl Reader {
    /// A number for the nodes made of one `<person-group>` or `<def-item>`, to tell which belong
    /// together.
    pub(super) fn next_group(&mut self) -> i64 {
        self.groups += 1;
        self.groups
    }

    fn warn(&mut self, feature: &str, message: impl Into<String>) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost(feature.to_string()),
            message,
        ));
    }

    /// Keep what stands next to the root element as metadata, except for text and further
    /// elements, which are returned as content.
    fn outside_root(&mut self, key: &str, nodes: &[JNode]) -> Vec<Node> {
        let mut xml = String::new();
        let mut content = Vec::new();
        for node in nodes {
            match node {
                JNode::Text { content, .. } if is_blank(content) => xml.push_str(content),
                JNode::Text { .. }
                | JNode::Cdata { .. }
                | JNode::EntityRef { .. }
                | JNode::Element { .. } => {
                    content.extend(self.children(std::slice::from_ref(node), Context::default()))
                }
                _ => xml.push_str(&fragment(node)),
            }
        }
        let xml = xml.trim_matches(SPACE);
        if !xml.is_empty() {
            self.metadata.set(key, xml);
        }
        content
    }

    pub(super) fn children(&mut self, nodes: &[JNode], context: Context<'_>) -> Vec<Node> {
        let parent = context.parent;
        let has_text = !parent.is_empty() && !is_element_only(parent);
        let mut out: Vec<Node> = Vec::new();
        // The comments and instructions in `<article>` that wait for the element they precede.
        let mut unplaced: Vec<usize> = Vec::new();
        for child in nodes {
            match child {
                JNode::Element {
                    name,
                    attrs,
                    children,
                    ..
                } => {
                    if context.depth == 1 && parent == "article" {
                        place(&mut out, &mut unplaced, name);
                    }
                    let scope = self.namespaces.len();
                    let declared = attrs.iter().filter(|a| a.name.starts_with("xmlns:"));
                    self.namespaces.extend(declared.cloned());
                    if context.depth == 0 {
                        self.root_namespaces = self.namespaces.len();
                    }
                    if context.depth < MAX_DEPTH {
                        self.element(child, (name, attrs, children), context, &mut out);
                    } else {
                        self.warn(
                            "deep-nesting",
                            format!("kept <{name}> as XML: it is nested too deeply"),
                        );
                        out.push(raw_node(context.inline, fragment(child)));
                    }
                    self.namespaces.truncate(scope);
                }
                JNode::Text { content, .. } if !has_text && is_blank(content) => {}
                _ => {
                    self.leaf(child, context.inline || has_text, &mut out);
                    let is_raw = out
                        .last()
                        .is_some_and(|n| n.kind.as_str() == node::RAW_BLOCK);
                    if context.depth == 1 && parent == "article" && is_raw {
                        unplaced.push(out.len() - 1);
                    }
                }
            }
        }
        place(&mut out, &mut unplaced, "");
        let is_block = is_block_element(parent) && !has_inline_content(parent);
        if has_text {
            trim_blanks(out, is_block)
        } else {
            out
        }
    }

    /// Convert a node other than an element.
    pub(super) fn leaf(&mut self, node: &JNode, inline: bool, out: &mut Vec<Node>) {
        out.push(match node {
            JNode::Text { content, .. } | JNode::Cdata { content, .. } => text(content),
            JNode::EntityRef { name, .. } => {
                raw_node(true, format!("&{name};")).prop("jats:entity", name.clone())
            }
            _ => raw_node(inline, fragment(node)),
        });
    }

    fn element(
        &mut self,
        element: &JNode,
        (name, attrs, kids): (&str, &[Attribute<'static>], &[JNode]),
        context: Context<'_>,
        out: &mut Vec<Node>,
    ) {
        let mut inside = Context {
            parent: name,
            inline: context.inline || has_inline_content(name),
            sec_depth: context.sec_depth + usize::from(name == "sec"),
            depth: context.depth + 1,
        };

        match (context.parent, name) {
            ("article", "front" | "body" | "back")
                if context.depth == 1 && !self.parts.iter().any(|part| part == name) =>
            {
                self.parts.push(name.to_string());
                // These have no node. A document has one of each.
                for (key, value) in attributes::properties(&format!("{name}-attr"), attrs) {
                    self.metadata.set(key, value);
                }
                let children = self.children(kids, inside);
                out.extend(children.into_iter().map(|child| match name {
                    "body" => child,
                    _ => child.prop("jats:part", name),
                }));
                return;
            }
            ("front", JOURNAL | ARTICLE)
                if context.depth == 2 && !self.metadata.contains(&format!("jats:{name}")) =>
            {
                let xml = fragment(element);
                self.metadata.set(format!("jats:{name}"), xml);
                return;
            }
            _ => {}
        }

        if matches!(name, "disp-formula" | "inline-formula")
            && let Some(formula) = formula(name, attrs, kids)
        {
            out.push(self.bind_namespaces(formula));
            return;
        }
        // Mathematics can stand by itself, too.
        if (is_mathml(element) || name == "tex-math")
            && let Some(formula) = formula("", &[], std::slice::from_ref(element))
        {
            let mut formula = self.bind_namespaces(formula.prop("jats:bare", true));
            if !context.inline && is_element_only(context.parent) {
                formula.kind = "math_display".into();
            }
            out.push(formula);
            return;
        }
        if context.inline && is_block_element(name) && name != "fn" {
            let node = match name {
                "preformat" => code(node::CODE, name, attrs, kids),
                _ => Node::new(node::SPAN)
                    .prop("jats:tag", name.to_string())
                    .children(self.children(kids, inside)),
            };
            out.push(attach_attrs(node, name, attrs));
            return;
        }

        let node = match name {
            "ref" => {
                inside.inline = true;
                out.push(self.reference(attrs, kids, inside));
                return;
            }
            "def-item" => {
                let group = self.next_group();
                let mut children = self.children(kids, inside);
                for child in &mut children {
                    child.props.set("jats:def-item", group);
                }
                match children.first_mut() {
                    Some(first) => {
                        for (key, value) in attributes::properties("def-item-attr", attrs) {
                            first.props.set(key, value);
                        }
                    }
                    None => self.warn("def-item", "dropped an empty <def-item>"),
                }
                out.extend(children);
                return;
            }
            "graphic" | "inline-graphic" => self.image(name, attrs, kids, inside),

            // `<code>` may stand in running text as well as on its own.
            "code" if context.parent == "p" || context.inline => {
                code(node::CODE, name, attrs, kids)
            }
            "preformat" if context.inline => code(node::CODE, name, attrs, kids),
            "monospace" => code(node::CODE, name, attrs, kids),
            "code" | "preformat" => code(node::CODE_BLOCK, name, attrs, kids),
            _ => {
                if name == "fn" {
                    inside.inline = false;
                }
                let children = self.children(kids, inside);
                convert_element(name, attrs, kids, children, context)
            }
        };
        out.push(attach_attrs(node, name, attrs));
    }

    fn image(
        &mut self,
        name: &str,
        attrs: &[Attribute<'static>],
        kids: &[JNode],
        inside: Context<'_>,
    ) -> Node {
        let is_plain_alt = |kid: &JNode| {
            kid.name() == Some("alt-text")
                && kid.attrs().is_some_and(<[_]>::is_empty)
                && !has_markup(kid.children().unwrap_or_default())
        };
        let alt = kids.iter().position(is_plain_alt);
        let mut image = Node::new(node::IMAGE).prop("jats:tag", name.to_string());
        if let Some(url) = href(attrs) {
            image = image.prop(prop::URL, url.into_owned());
        }
        if let Some(title) = attr(attrs, "xlink:title") {
            image = image.prop(prop::TITLE, title.into_owned());
        }
        if let Some(alt) = alt {
            image = image.prop(prop::ALT, kids[alt].text_content());
        }
        for (i, kid) in kids.iter().enumerate() {
            if Some(i) != alt {
                image = image.children(self.children(std::slice::from_ref(kid), inside));
            }
        }
        image
    }

    /// Add to the MathML of a formula the namespace declarations it relies on, so that it can be
    /// used elsewhere. The root's are noted, for the writer to leave them out again.
    fn bind_namespaces(&self, mut formula: Node) -> Node {
        if formula.props.get_str("math:format") != Some("mathml") {
            return formula;
        }
        let Some(source) = formula.props.get_str("math:source") else {
            return formula;
        };
        let is_missing = |a: &Attribute<'_>| {
            let prefix = &a.name["xmlns:".len()..];
            source.contains(&format!("{prefix}:")) && !source.contains(&format!("{}=", a.name))
        };
        let declare = |attributes: &[Attribute<'static>]| {
            let missing = attributes.iter().filter(|a| is_missing(a));
            missing.map(namespace_declaration).collect::<String>()
        };
        let (root, inner) = self.namespaces.split_at(self.root_namespaces);
        let (root, inner) = (declare(root), declare(inner));
        let at = source.find(|c| SPACE.contains(&c) || matches!(c, '>' | '/'));
        let Some(at) = at.filter(|_| !(root.is_empty() && inner.is_empty())) else {
            return formula;
        };
        let source = format!("{}{root}{inner}{}", &source[..at], &source[at..]);
        formula.props.set("math:source", source);
        if !root.is_empty() {
            formula.props.set("jats:root-xmlns", root);
        }
        formula
    }
}

/// An `xmlns:*` attribute as written in a tag.
pub(super) fn namespace_declaration(attribute: &Attribute<'_>) -> String {
    let tag = fragment(&header::element(
        "a",
        vec![attribute.clone().into_owned()],
        vec![],
    ));
    tag["<a".len()..tag.len() - "/>".len()].to_string()
}

/// Whether `text` is only XML white space, which leaves out no-break spaces.
pub(super) fn is_blank(text: &str) -> bool {
    text.trim_matches(SPACE).is_empty()
}

/// Mark the nodes at `unplaced`, children of `<article>`, with where they go: `first`, `before-*`
/// one of its parts, or `after` them.
fn place(out: &mut [Node], unplaced: &mut Vec<usize>, next: &str) {
    let place = match next {
        "front" | "body" | "back" => format!("before-{next}"),
        "processing-meta" => "first".to_string(),
        _ => "after".to_string(),
    };
    for at in unplaced.drain(..) {
        out[at].props.set("jats:part", place.clone());
    }
}

fn text(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content.to_string())
}

fn raw_node(inline: bool, xml: String) -> Node {
    let kind = if inline {
        node::RAW_INLINE
    } else {
        node::RAW_BLOCK
    };
    Node::new(kind)
        .prop(prop::FORMAT, "jats")
        .prop(prop::CONTENT, xml)
}

/// The text of a text node.
pub(super) fn plain_text(node: &Node) -> Cow<'_, str> {
    Cow::Borrowed(node.props.get_str(prop::CONTENT).unwrap_or_default())
}

pub(super) fn fragment(node: &JNode) -> String {
    String::from_utf8_lossy(&emit_fragment(std::slice::from_ref(node))).into_owned()
}

fn is_mathml(node: &JNode) -> bool {
    node.name()
        .is_some_and(|name| name.rsplit(':').next() == Some("math"))
}

fn has_markup(nodes: &[JNode]) -> bool {
    nodes
        .iter()
        .any(|n| !matches!(n, JNode::Text { .. } | JNode::Cdata { .. }))
}

fn href<'a>(attrs: &'a [Attribute<'static>]) -> Option<Cow<'a, str>> {
    attr(attrs, "xlink:href").or_else(|| attr(attrs, "href"))
}

fn alignment(value: &str) -> Option<&str> {
    Some(value).filter(|value| matches!(*value, "left" | "center" | "right"))
}

/// Whether the conversion of `<name>` to `node` put `attribute` into a property of its own.
fn is_modeled(name: &str, node: &Node, attribute: &Attribute<'_>) -> bool {
    let key = &*attribute.name;
    match name {
        "ext-link" => matches!(key, "xlink:href" | "href" | "ext-link-type" | "xlink:title"),
        "graphic" | "inline-graphic" => matches!(key, "xlink:href" | "href" | "xlink:title"),
        "xref" => matches!(key, "rid" | "ref-type"),
        "list" => matches!(key, "list-type" | "continued-from"),
        "underline" => key == "underline-style",
        "td" | "th" => matches!(key, "colspan" | "rowspan" | "align") && node.props.contains(key),
        "pub-id" => key == "pub-id-type",
        "code" | "preformat" => node.props.get_str("jats:language-attr") == Some(key),
        _ => false,
    }
}

/// Keep the attributes that the conversion of `<name>` hasn't taken: `id` and `xml:lang` as the
/// properties they have in every format, the others as `jats:attr:*`.
pub(super) fn attach_attrs(mut node: Node, name: &str, attrs: &[Attribute<'static>]) -> Node {
    // On code, the language is the programming language.
    let is_code = matches!(node.kind.as_str(), node::CODE_BLOCK | node::CODE);
    for attribute in attrs {
        let key = match &*attribute.name {
            "id" => prop::ID.to_string(),
            "xml:lang" if !is_code => prop::LANGUAGE.to_string(),
            key => format!("jats:{}:{key}", attributes::OWN),
        };
        if let Some((key, xml)) = attributes::xml_property(attributes::OWN, attribute) {
            node = node.prop(key, xml);
        }
        if !is_modeled(name, &node, attribute) {
            node = node.prop(key, attribute.value.to_string());
        }
    }
    node
}

/// An element without a node kind of its own.
fn generic(name: &str, children: Vec<Node>, context: Context<'_>) -> Node {
    let is_block =
        is_block_element(name) || (!has_inline_content(name) && children.iter().any(is_block));
    let kind = if is_block && !context.inline {
        node::DIV
    } else {
        node::SPAN
    };
    Node::new(kind)
        .prop("jats:tag", name.to_string())
        .children(children)
}

fn convert_element(
    name: &str,
    attrs: &[Attribute<'static>],
    kids: &[JNode],
    children: Vec<Node>,
    context: Context<'_>,
) -> Node {
    // The attributes `names`, as the properties `jats:{name}`.
    let keep = |mut node: Node, names: &[&str]| {
        for name in names {
            if let Some(value) = attr(attrs, name) {
                node = node.prop(format!("jats:{name}"), value.into_owned());
            }
        }
        node
    };
    match name {
        // `jats:tag` tells `<article-title>` and `<subtitle>` from `<title>`.
        "title" | "article-title" | "subtitle" => {
            let level = match context.parent {
                "sec" => 1 + context.sec_depth.max(1),
                "article" | "front" => 1,
                "fig" | "table-wrap" => 3,
                _ => 2,
            };
            Node::new(node::HEADING)
                .prop(prop::LEVEL, level as i64)
                .prop("jats:tag", name.to_string())
                .children(children)
        }
        "p" if children.iter().any(is_block) => Node::new(node::DIV)
            .prop("jats:tag", "p")
            .children(split_paragraphs(children)),
        "p" => Node::new(node::PARAGRAPH).children(children),

        "list" => {
            let ordered = matches!(
                attr(attrs, "list-type").as_deref(),
                Some("order" | "alpha-lower" | "alpha-upper" | "roman-lower" | "roman-upper")
            );
            let node = Node::new(node::LIST)
                .prop(prop::ORDERED, ordered)
                .children(children);
            keep(node, &["list-type", "continued-from"])
        }
        "list-item" => Node::new(node::LIST_ITEM).children(children),
        "def-list" => Node::new(node::DEFINITION_LIST).children(children),
        "term" if context.parent == "def-item" => {
            Node::new(node::DEFINITION_TERM).children(children)
        }
        "def" => Node::new(node::DEFINITION_DESC).children(children),
        "disp-quote" => Node::new(node::BLOCKQUOTE).children(children),
        "hr" => Node::new(node::HORIZONTAL_RULE),

        "italic" => Node::new(node::EMPHASIS).children(children),
        "bold" => Node::new(node::STRONG).children(children),
        "underline" => keep(
            Node::new(node::UNDERLINE).children(children),
            &["underline-style"],
        ),
        "strike" => Node::new(node::STRIKEOUT).children(children),
        "sub" => Node::new(node::SUBSCRIPT).children(children),
        "sup" => Node::new(node::SUPERSCRIPT).children(children),
        "sc" => Node::new(node::SMALL_CAPS).children(children),
        "break" => Node::new(node::LINE_BREAK),

        "ext-link" => {
            let mut node = Node::new(node::LINK)
                .prop("jats:tag", "ext-link")
                .children(children);
            for (key, value) in [
                (prop::URL, href(attrs)),
                (prop::TITLE, attr(attrs, "xlink:title")),
            ] {
                if let Some(value) = value {
                    node = node.prop(key, value.into_owned());
                }
            }
            keep(node, &["ext-link-type"])
        }
        "uri" => {
            let text = kids.iter().map(JNode::text_content).collect::<String>();
            Node::new(node::LINK)
                .prop("jats:tag", "uri")
                .prop(prop::URL, href(attrs).map_or(text, Cow::into_owned))
                .children(children)
        }
        "xref" => {
            let rid = attr(attrs, "rid");
            if attr(attrs, "ref-type").as_deref() == Some("fn") {
                footnote(Node::new(node::FOOTNOTE_REF).children(children), rid)
            } else {
                let mut node = Node::new(node::LINK)
                    .prop("jats:tag", "xref")
                    .children(children);
                if let Some(rid) = rid {
                    node = node.prop(prop::URL, format!("#{rid}"));
                }
                keep(node, &["ref-type"])
            }
        }
        "fn" => footnote(
            Node::new(node::FOOTNOTE_DEF).children(children),
            attr(attrs, "id"),
        ),

        "fig" => Node::new(node::FIGURE).children(children),
        "fig-group" | "table-wrap" => Node::new(node::FIGURE)
            .prop("jats:tag", name.to_string())
            .children(children),
        "caption" => Node::new("figcaption")
            .prop("html:tag", "figcaption")
            .children(children),

        "table" => Node::new(node::TABLE).children(children),
        "thead" => Node::new(node::TABLE_HEAD).children(children),
        "tbody" => Node::new(node::TABLE_BODY).children(children),
        "tfoot" => Node::new(node::TABLE_FOOT).children(children),
        "tr" => Node::new(node::TABLE_ROW).children(children),
        "th" | "td" => {
            let kind = if name == "th" {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let children = if children.iter().any(is_block) {
                split_paragraphs(children)
            } else {
                children
            };
            let mut node = Node::new(kind).children(children);
            for key in [prop::COLSPAN, prop::ROWSPAN] {
                if let Some(n) = attr(attrs, key).and_then(|s| s.parse::<i64>().ok()) {
                    node = node.prop(key, n);
                }
            }
            if let Some(align) = attr(attrs, "align").as_deref().and_then(alignment) {
                node = node.prop(prop::ALIGN, align);
            }
            node
        }

        "ref-list" => Node::new(node::BIBLIOGRAPHY).children(children),

        _ => generic(name, children, context),
    }
}

/// Label a footnote or a reference to one with its id, the first one if it refers to several.
fn footnote(node: Node, id: Option<Cow<'_, str>>) -> Node {
    match id {
        Some(id) => node
            .prop(
                prop::LABEL,
                id.split_whitespace().next().unwrap_or_default(),
            )
            .prop("jats:id", id.into_owned()),
        None => node,
    }
}

/// A code node holds only text, so the content is kept as XML too if it has markup.
fn code(kind: &str, name: &str, attrs: &[Attribute<'static>], kids: &[JNode]) -> Node {
    let content = kids.iter().map(JNode::text_content).collect::<String>();
    let mut node = Node::new(kind)
        .prop(prop::CONTENT, content)
        .prop("jats:tag", name.to_string());
    if has_markup(kids) {
        node = node.prop("jats:content-raw", fragments(kids));
    }
    let language = ["language", "content-type"]
        .into_iter()
        .filter(|_| name != "monospace")
        .find_map(|key| Some((key, attr(attrs, key)?)));
    if let Some((key, language)) = language {
        node = node
            .prop(prop::LANGUAGE, language.into_owned())
            .prop("jats:language-attr", key);
    }
    node
}

fn fragments<'a>(nodes: impl IntoIterator<Item = &'a JNode>) -> String {
    nodes.into_iter().map(fragment).collect()
}

/// A formula that consists of an optional label and TeX or MathML, or `<alternatives>` that
/// include one of them. MathML is preferred, the other alternatives are kept as XML. If there are
/// comments as well, all of the content is kept as XML too.
pub(super) fn formula(name: &str, attrs: &[Attribute<'static>], kids: &[JNode]) -> Option<Node> {
    let is_math = |n: &JNode| n.name() == Some("tex-math") || is_mathml(n);
    let is_comment = |n: &JNode| {
        matches!(
            n,
            JNode::Comment { .. } | JNode::ProcessingInstruction { .. }
        )
    };
    let mut content = kids
        .iter()
        .filter(|n| !matches!(n, JNode::Text { content, .. } if is_blank(content)))
        .filter(|n| !is_comment(n))
        .peekable();
    let label = content.next_if(|n| {
        n.name() == Some("label")
            && n.attrs().is_some_and(<[_]>::is_empty)
            && !has_markup(n.children().unwrap_or_default())
    });
    let only = content.next().filter(|_| content.peek().is_none())?;
    let mut others = None;
    let mut has_comments = kids.iter().any(is_comment);
    let math = if only.name() == Some("alternatives") {
        let alternatives = only.children().unwrap_or_default();
        let math = alternatives
            .iter()
            .find(|n| is_mathml(n))
            .or_else(|| alternatives.iter().find(|n| is_math(n)))?;
        let is_other = |n: &&JNode| n.name().is_some() && !std::ptr::eq(*n, math);
        others = Some(fragments(alternatives.iter().filter(is_other)));
        has_comments |= alternatives.iter().any(is_comment)
            || only.attrs().is_some_and(|attrs| !attrs.is_empty());
        math
    } else {
        Some(only).filter(|n| is_math(n))?
    };

    let kind = if name == "disp-formula" {
        "math_display"
    } else {
        "math_inline"
    };
    let mut node = Node::new(kind);
    if is_mathml(math) {
        node = node
            .prop("math:source", fragment(math))
            .prop("math:format", "mathml");
    } else {
        node = node.prop("math:source", math.text_content());
        has_comments |= has_markup(math.children().unwrap_or_default());
        let attrs = math.attrs().unwrap_or_default();
        for (key, value) in attributes::properties("tex-math-attr", attrs) {
            node = node.prop(key, value);
        }
    }
    if let Some(label) = label {
        node = node.prop(prop::LABEL, label.text_content());
    }
    if let Some(others) = others {
        node = node.prop("jats:alternatives-raw", others);
    }
    if has_comments {
        node = node.prop("jats:content-raw", fragments(kids));
    }
    Some(attach_attrs(node, name, attrs))
}

/// Put the inline nodes between blocks into paragraphs marked `jats:implied`.
fn split_paragraphs(children: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut run = Vec::new();
    let flush = |run: &mut Vec<Node>, out: &mut Vec<Node>| {
        if !run.is_empty() {
            out.push(
                Node::new(node::PARAGRAPH)
                    .prop("jats:implied", true)
                    .children(std::mem::take(run)),
            );
        }
    };
    for child in children {
        if is_block(&child) {
            flush(&mut run, &mut out);
            out.push(child);
        } else {
            run.push(child);
        }
    }
    flush(&mut run, &mut out);
    out
}

fn is_block(node: &Node) -> bool {
    matches!(
        node.kind.as_str(),
        node::PARAGRAPH
            | node::HEADING
            | node::CODE_BLOCK
            | node::BLOCKQUOTE
            | node::LIST
            | node::DEFINITION_LIST
            | node::TABLE
            | node::FIGURE
            | node::HORIZONTAL_RULE
            | node::DIV
            | node::BIBLIOGRAPHY
    )
}

/// Drop white space next to blocks, and at the ends of a block: it is indentation. The ends of
/// inline elements stay as they are.
fn trim_blanks(nodes: Vec<Node>, in_block: bool) -> Vec<Node> {
    let blank = |n: &Node| n.kind.as_str() == node::TEXT && is_blank(&plain_text(n));
    let keeps = |n: Option<&Node>| n.map_or(!in_block, |n| !is_block(n));
    let keep: Vec<bool> = (0..nodes.len())
        .map(|i| {
            !blank(&nodes[i])
                || (keeps(i.checked_sub(1).and_then(|i| nodes.get(i))) && keeps(nodes.get(i + 1)))
        })
        .collect();
    nodes
        .into_iter()
        .zip(keep)
        .filter_map(|(node, keep)| keep.then_some(node))
        .collect()
}
