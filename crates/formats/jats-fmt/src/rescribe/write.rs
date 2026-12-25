use std::collections::{BTreeSet, HashMap};

use crate::names::{is_char, is_name, is_name_char};
use crate::{Attribute, Emit as _, JatsDoc, Node as JNode, Span, XmlDecl};
use rescribe_core::{
    ConversionResult, Document, EmitError, FidelityWarning, Node, PropValue, Properties, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

use super::attributes::{self, Written};
use super::bibliography::field_tag;
use super::header::{self, element, kept_xml, raw, text};
use super::read::namespace_declaration;

/// Emit a document as JATS XML.
///
/// Metadata that has no JATS element of its own is written as `<custom-meta>`.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = Writer::default();
    for (id, resource) in &doc.resources {
        let name = resource.name.as_deref().unwrap_or(id.as_str());
        writer
            .resources
            .insert(id.as_str().to_string(), name.to_string());
        writer.warnings.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::ResourceFailed(id.clone()),
            format!("JATS can't contain files; `{name}` has to be supplied beside the document"),
        ));
    }
    let outside = |key| doc.metadata.get_str(key).map(raw);
    let mut nodes = Vec::new();
    nodes.extend(outside("jats:prolog"));
    nodes.push(writer.article(doc));
    nodes.extend(outside("jats:epilog"));
    let tree = JatsDoc {
        xml_decl: Some(XmlDecl {
            version: "1.0".to_string(),
            encoding: Some("UTF-8".to_string()),
            standalone: doc.metadata.get_str("jats:standalone").map(str::to_string),
            span: Span::NONE,
        }),
        nodes,
    };
    Ok(ConversionResult::with_warnings(
        tree.emit(),
        writer.warnings,
    ))
}

/// XML kept beside the text it means, if that text hasn't been changed since.
fn unchanged(xml: Option<&str>, meaning: &str) -> Option<JNode> {
    let xml = xml?;
    let text: String = kept_xml(xml).iter().map(JNode::text_content).collect();
    (text == meaning).then(|| raw(xml))
}

/// The `id` of a footnote, or of the one that a reference is to: what it was read from, or a valid one
/// made of the label.
fn footnote_id(node: &Node) -> Option<String> {
    let label = node.props.get_str(prop::LABEL)?;
    if let Some(id) = node.props.get_str("jats:id")
        && id.split_whitespace().next().unwrap_or_default() == label
    {
        return Some(id.to_string());
    }
    let id = if is_name(label) {
        label.to_string()
    } else {
        format!("fn-{label}")
    };
    let escape = |c| match c {
        _ if is_name_char(c) => c.to_string(),
        _ => format!("_x{:x}_", u32::from(c)),
    };
    Some(id.chars().map(escape).collect())
}

fn list_type(style: &str) -> Option<&'static str> {
    Some(match style {
        "decimal" => "order",
        "lower-alpha" => "alpha-lower",
        "upper-alpha" => "alpha-upper",
        "lower-roman" => "roman-lower",
        "upper-roman" => "roman-upper",
        "disc" | "circle" | "square" | "bullet" => "bullet",
        "none" => "simple",
        _ => return None,
    })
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
            | node::SMALL_CAPS
            | node::ALL_CAPS
            | node::HIDDEN
            | node::CODE
            | node::LINK
            | node::LINE_BREAK
            | node::SOFT_BREAK
            | node::SPAN
            | node::RAW_INLINE
            | node::FOOTNOTE_REF
            | node::QUOTED
            | node::CITE
            | "math_inline"
    )
}

/// Nodes that can stand among blocks as well as in text, such as a `<label>`.
fn is_bare(node: &Node) -> bool {
    match node.kind.as_str() {
        node::SPAN => node.props.contains("jats:tag"),
        node::RAW_INLINE => node.props.get_str(prop::FORMAT) == Some("jats"),
        "math_inline" => node.props.contains("jats:bare"),
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Writer {
    warnings: Vec<FidelityWarning>,
    /// What has been warned about once.
    warned: BTreeSet<(String, String)>,
    /// File names by resource id.
    resources: HashMap<String, String>,
    /// The `xmlns:*` attributes of the root element.
    namespaces: Vec<Attribute<'static>>,
}

impl Writer {
    fn article(&mut self, doc: &Document) -> JNode {
        let mut nodes: &[Node] = &doc.content.children;
        // What stands before and after the root element, where it can't be written.
        let mut outside: [&[Node]; 2] = [&[], &[]];
        let is_article = |n: &Node| {
            n.kind.as_str() == node::DIV && n.props.get_str("jats:tag") == Some("article")
        };
        let article = nodes.iter().position(is_article);
        let from_jats = article.is_some();
        let props = if let Some(at) = article {
            let article = &nodes[at];
            outside = [&nodes[..at], &nodes[at + 1..]];
            nodes = &article.children;
            &article.props
        } else {
            &Properties::default()
        };
        let mut attrs = Written::new(attributes::OWN, props);
        for (key, name) in [(prop::ID, "id"), (prop::LANGUAGE, "xml:lang")] {
            if let Some(value) = props.get_str(key) {
                attrs.set(name, value);
            }
        }
        attrs.add_kept();
        if !from_jats {
            attrs.set("article-type", "research-article");
            if let Some(language) = doc.metadata.get_str(prop::LANGUAGE) {
                attrs.set("xml:lang", language);
            }
        }
        attrs.set("xmlns:xlink", "http://www.w3.org/1999/xlink");
        let attrs = attrs.into_vec();
        let declared = attrs.iter().filter(|a| a.name.starts_with("xmlns:"));
        self.namespaces = declared.cloned().collect();

        let [mut first, mut front, mut body, mut back, mut after] = [const { Vec::new() }; 5];
        let mut before = HashMap::new();
        for node in outside[0].iter().chain(nodes).chain(outside[1]) {
            let part = node.props.get_str("jats:part");
            let tag = node.props.get_str("jats:tag");
            match (part, node.kind.as_str(), tag) {
                (Some("first"), ..) => first.push(node),
                (Some("after"), ..) => after.push(node),
                (Some("front"), ..) => front.push(node),
                (Some("back"), ..) | (None, node::BIBLIOGRAPHY, _) => back.push(node),
                (_, node::DIV, Some("processing-meta")) => first.push(node),
                (_, node::DIV, Some("sub-article" | "response" | "floats-group")) => {
                    after.push(node);
                }
                (Some(part), ..) if part.starts_with("before-") => {
                    let nodes: &mut Vec<_> = before.entry(&part["before-".len()..]).or_default();
                    nodes.push(node);
                }
                _ => body.push(node),
            }
        }

        let mut children = self.blocks(&first);
        let mut metadata = doc.metadata.clone();
        if !from_jats {
            metadata.remove(prop::LANGUAGE);
        }
        let mut problems = Vec::new();
        let mut front_children = header::write(&metadata, |key, problem| {
            problems.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::FeatureLost("metadata".to_string()),
                format!("dropped the metadata `{key}`: {problem}"),
            ));
        });
        self.warnings.append(&mut problems);
        front_children.extend(self.blocks(&front));
        let parts = [
            ("front", front_children, false),
            ("body", self.sections(&body), !from_jats),
            ("back", self.sections(&back), false),
        ];
        for (name, content, is_required) in parts {
            children.extend(self.blocks(&before.remove(name).unwrap_or_default()));
            let set = format!("{name}-attr");
            let attrs = Written::kept(&set, &doc.metadata).into_vec();
            if is_required || !content.is_empty() || !attrs.is_empty() {
                children.push(element(name, attrs, content));
            }
        }
        children.extend(self.blocks(&after));
        element("article", attrs, children)
    }

    /// The attributes any element can have.
    pub(super) fn common_attrs<'a>(&mut self, node: &'a Node) -> Written<'a> {
        let mut attrs = Written::new(attributes::OWN, &node.props);
        let id = node.props.get_str(prop::ID);
        if node.kind.as_str() == node::FOOTNOTE_DEF
            && let Some(label) = footnote_id(node)
        {
            if id.is_some_and(|id| id != label) {
                self.warn_property(node, prop::ID);
            }
            attrs.set("id", &label);
        } else if let Some(id) = id {
            attrs.set("id", id);
        }
        // On code, the language is the programming language.
        if !matches!(node.kind.as_str(), node::CODE_BLOCK | node::CODE)
            && let Some(language) = node.props.get_str(prop::LANGUAGE)
        {
            attrs.set("xml:lang", language);
        }
        attrs.add_kept();
        attrs
    }

    fn warn_property(&mut self, node: &Node, key: &str) {
        let kind = node.kind.as_str();
        if self.warned.insert((kind.to_string(), key.to_string())) {
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedProperty(key.to_string()),
                format!("dropped the property `{key}` of '{kind}'"),
            ));
        }
    }

    /// Warn about the properties of `node` that mean something and aren't written. Those in the
    /// namespace of another format are for that format's writer.
    pub(super) fn check(&mut self, node: &Node) {
        let kind = node.kind.as_str();
        for (key, value) in node.props.iter() {
            let is_cell = matches!(kind, node::TABLE_CELL | node::TABLE_HEADER);
            let is_written = match key.as_str() {
                prop::ID | prop::LANGUAGE => kind != node::DIV || node.props.contains("jats:tag"),
                prop::STYLE_ALIGN => is_cell,
                key if key.contains(':') => {
                    !key.starts_with("style:") && !key.starts_with("layout:")
                }
                prop::CONTENT => {
                    if matches!(value, PropValue::String(s) if !s.chars().all(is_char)) {
                        self.warn_character();
                    }
                    true
                }
                prop::ALIGN => is_cell,
                prop::COLSPAN | prop::ROWSPAN => is_cell,
                prop::LEVEL => kind == node::HEADING,
                prop::ORDERED => kind == node::LIST,
                prop::LIST_STYLE => {
                    matches!(value, PropValue::String(s) if list_type(s).is_some())
                }
                prop::START => *value == PropValue::Int(1),
                prop::URL => matches!(kind, node::LINK | node::IMAGE),
                prop::TITLE => {
                    kind == node::IMAGE || (kind == node::LINK && link_tag(node) == "ext-link")
                }
                prop::ALT | prop::RESOURCE_ID => kind == node::IMAGE,
                prop::LABEL => matches!(
                    kind,
                    node::FOOTNOTE_REF | node::FOOTNOTE_DEF | "math_inline" | "math_display"
                ),
                prop::QUOTE_TYPE => kind == node::QUOTED,
                prop::FORMAT => matches!(kind, node::RAW_BLOCK | node::RAW_INLINE),
                prop::DATE => kind == node::BIBLIOGRAPHY_ENTRY,
                prop::FIELD_ROLE => kind == node::BIBLIOGRAPHY_FIELD,
                prop::FIELD_SCHEME => field_tag(node) == "pub-id",
                _ => false,
            };
            if !is_written {
                self.warn_property(node, key);
            }
        }
    }

    fn warn_character(&mut self) {
        let key = (String::new(), String::new());
        if self.warned.insert(key) {
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::FeatureLost("control-character".to_string()),
                "replaced characters that XML can't contain",
            ));
        }
    }

    // ── Blocks ──────────────────────────────────────────────────────────────

    /// Write `nodes` where sections can stand: each heading starts a `<sec>` that lasts until the
    /// next one of its level or above.
    fn sections(&mut self, nodes: &[&Node]) -> Vec<JNode> {
        let level = |node: &Node| match node.kind.as_str() {
            // The title of `<back>` itself has no section.
            node::HEADING if !node.props.contains("jats:part") => {
                Some(node.props.get_int(prop::LEVEL).unwrap_or(1))
            }
            _ => None,
        };
        // Sections not closed yet, with their levels.
        let mut open: Vec<(i64, Vec<JNode>)> = Vec::new();
        let mut out = Vec::new();
        fn close(open: &mut Vec<(i64, Vec<JNode>)>, out: &mut Vec<JNode>) {
            if let Some((_, children)) = open.pop() {
                let parent = open.last_mut().map_or(out, |(_, children)| children);
                parent.push(element("sec", vec![], children));
            }
        }
        let mut at = 0;
        while at < nodes.len() {
            let blocks = if let Some(level) = level(nodes[at]) {
                while open.last().is_some_and(|(outer, _)| *outer >= level) {
                    close(&mut open, &mut out);
                }
                open.push((level, Vec::new()));
                at += 1;
                self.block(nodes[at - 1])
            } else {
                let end = nodes[at..]
                    .iter()
                    .position(|n| level(n).is_some())
                    .map_or(nodes.len(), |n| at + n);
                let blocks = self.blocks(&nodes[at..end]);
                at = end;
                blocks
            };
            open.last_mut()
                .map_or(&mut out, |(_, children)| children)
                .extend(blocks);
        }
        while !open.is_empty() {
            close(&mut open, &mut out);
        }
        out
    }

    /// Write `nodes` where only blocks can stand: text in between goes into paragraphs.
    fn blocks(&mut self, nodes: &[&Node]) -> Vec<JNode> {
        let mut out = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) == is_inline(b)) {
            if !is_inline(run[0]) {
                for node in run {
                    out.extend(self.block(node));
                }
                continue;
            }
            let mut inlines = Vec::new();
            for node in run {
                inlines.extend(self.inline(node));
            }
            if run.iter().all(|node| is_bare(node)) {
                out.extend(inlines);
            } else {
                out.push(element("p", vec![], inlines));
            }
        }
        out
    }

    fn block_children(&mut self, node: &Node) -> Vec<JNode> {
        self.blocks(&node.children.iter().collect::<Vec<_>>())
    }

    /// Write the children of an element that can contain both text and blocks.
    fn mixed_children(&mut self, node: &Node) -> Vec<JNode> {
        let mut out = Vec::new();
        for child in &node.children {
            if child.props.get_bool("jats:implied") == Some(true) {
                out.extend(self.inline_children(child));
            } else if is_inline(child) {
                out.extend(self.inline(child));
            } else {
                out.extend(self.block(child));
            }
        }
        out
    }

    pub(super) fn inline_children(&mut self, node: &Node) -> Vec<JNode> {
        let mut out = Vec::new();
        for child in &node.children {
            out.extend(self.inline(child));
        }
        out
    }

    fn block(&mut self, node: &Node) -> Vec<JNode> {
        let mut attrs = self.common_attrs(node);
        self.check(node);
        let tag = node.props.get_str("jats:tag");
        let (name, children) = match node.kind.as_str() {
            node::DIV => match tag {
                Some(tag) => (tag, self.mixed_children(node)),
                None => return self.sections(&node.children.iter().collect::<Vec<_>>()),
            },
            node::DOCUMENT => return self.sections(&node.children.iter().collect::<Vec<_>>()),
            node::HEADING => (tag.unwrap_or("title"), self.inline_children(node)),
            node::PARAGRAPH => ("p", self.inline_children(node)),
            node::BLOCKQUOTE => ("disp-quote", self.block_children(node)),
            node::LIST => {
                let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
                let style = node.props.get_str(prop::LIST_STYLE).and_then(list_type);
                let default = if ordered { "order" } else { "bullet" };
                let list_type = node
                    .props
                    .get_str("jats:list-type")
                    .or(style)
                    .unwrap_or(default);
                attrs.set("list-type", list_type);
                if let Some(list) = node.props.get_str("jats:continued-from") {
                    attrs.set("continued-from", list);
                }
                ("list", self.block_children(node))
            }
            node::LIST_ITEM => ("list-item", self.block_children(node)),
            node::DEFINITION_LIST => ("def-list", self.definitions(node)),
            node::DEFINITION_TERM => ("term", self.inline_children(node)),
            node::DEFINITION_DESC => ("def", self.block_children(node)),
            node::CODE_BLOCK => {
                if let Some(language) = node.props.get_str(prop::LANGUAGE) {
                    let name = node.props.get_str("jats:language-attr");
                    attrs.set(name.unwrap_or("content-type"), language);
                }
                (tag.unwrap_or("code"), self.code(node))
            }
            node::HORIZONTAL_RULE => ("hr", vec![]),

            // `<table>` has to stand in a `<table-wrap>`.
            node::TABLE => {
                let table = element("table", attrs.into_vec(), self.block_children(node));
                return vec![element("table-wrap", vec![], vec![table])];
            }
            node::TABLE_HEAD => ("thead", self.block_children(node)),
            node::TABLE_BODY => ("tbody", self.block_children(node)),
            node::TABLE_FOOT => ("tfoot", self.block_children(node)),
            node::TABLE_ROW => ("tr", self.block_children(node)),
            node::TABLE_CELL | node::TABLE_HEADER => {
                for key in [prop::COLSPAN, prop::ROWSPAN] {
                    if let Some(n) = node.props.get_int(key) {
                        attrs.set(key, &n.to_string());
                    }
                }
                let align = node.props.get_str(prop::ALIGN);
                if let Some(align) = align.or(node.props.get_str(prop::STYLE_ALIGN)) {
                    attrs.set("align", align);
                }
                let is_header = node.kind.as_str() == node::TABLE_HEADER;
                let name = if is_header { "th" } else { "td" };
                (name, self.mixed_children(node))
            }
            node::FIGURE => {
                let has_table = node.children.iter().any(|c| c.kind.as_str() == node::TABLE);
                let name = tag.unwrap_or(if has_table { "table-wrap" } else { "fig" });
                let mut children = Vec::new();
                for run in node
                    .children
                    .iter()
                    .collect::<Vec<_>>()
                    .chunk_by(|a, b| (a.kind == b.kind) && a.kind.as_str() != node::TABLE)
                {
                    if name == "table-wrap" && run[0].kind.as_str() == node::TABLE {
                        let table = self.block_children(run[0]);
                        let attrs = self.common_attrs(run[0]).into_vec();
                        self.check(run[0]);
                        children.push(element("table", attrs, table));
                    } else {
                        children.extend(self.blocks(run));
                    }
                }
                (name, children)
            }
            "figcaption" | node::CAPTION => ("caption", self.block_children(node)),
            node::IMAGE => return vec![self.image(node, "graphic")],
            node::FOOTNOTE_DEF => ("fn", self.block_children(node)),
            "math_display" => return vec![self.formula(node, "disp-formula", attrs)],

            node::BIBLIOGRAPHY => ("ref-list", self.block_children(node)),
            node::BIBLIOGRAPHY_ENTRY => return vec![self.reference(node)],
            node::BIBLIOGRAPHY_FIELD => return vec![self.bibliography_field(node)],

            node::RAW_BLOCK => return self.raw(node),
            _ if is_inline(node) => ("p", self.inline(node)),
            kind => {
                self.warn_unsupported(kind);
                return self.blocks(&node.children.iter().collect::<Vec<_>>());
            }
        };
        vec![element(name, attrs.into_vec(), children)]
    }

    fn definitions(&mut self, node: &Node) -> Vec<JNode> {
        let mut out = Vec::new();
        let is_term = |n: &Node| n.kind.as_str() == node::DEFINITION_TERM;
        let mut rest = node.children.as_slice();
        while let Some((first, others)) = rest.split_first() {
            let group = first.props.get_int("jats:def-item");
            let is_definition = first.kind.as_str() == node::DEFINITION_DESC;
            if group.is_none() && !is_definition && !is_term(first) {
                out.extend(self.blocks(&[first]));
                rest = others;
                continue;
            }
            // Those read from one `<def-item>`, or else a term and the definitions after it.
            let belongs = |n: &Node| {
                n.props.get_int("jats:def-item") == group
                    && (group.is_some() || n.kind.as_str() == node::DEFINITION_DESC)
            };
            let len = 1 + others.iter().take_while(|n| belongs(n)).count();
            let (item, others) = rest.split_at(len);
            let attrs = Written::kept("def-item-attr", &first.props).into_vec();
            let children = self.blocks(&item.iter().collect::<Vec<_>>());
            out.push(element("def-item", attrs, children));
            rest = others;
        }
        out
    }

    fn code(&mut self, node: &Node) -> Vec<JNode> {
        let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
        let kept = node.props.get_str("jats:content-raw");
        vec![unchanged(kept, content).unwrap_or_else(|| text(content))]
    }

    fn image(&mut self, node: &Node, default: &str) -> JNode {
        let mut attrs = self.common_attrs(node);
        self.check(node);
        let resource = node.props.get_str(prop::RESOURCE_ID);
        let resource = resource.map(|id| self.resources.get(id).map_or(id, String::as_str));
        if let Some(url) = node.props.get_str(prop::URL).or(resource) {
            attrs.set("xlink:href", url);
        }
        if let Some(title) = node.props.get_str(prop::TITLE) {
            attrs.set("xlink:title", title);
        }
        let mut children = Vec::new();
        if let Some(alt) = node.props.get_str(prop::ALT).filter(|alt| !alt.is_empty()) {
            children.push(element("alt-text", vec![], vec![text(alt)]));
        }
        children.extend(self.mixed_children(node));
        let tag = node.props.get_str("jats:tag").unwrap_or(default);
        element(tag, attrs.into_vec(), children)
    }

    fn raw(&mut self, node: &Node) -> Vec<JNode> {
        if let Some(name) = node.props.get_str("jats:entity") {
            return vec![JNode::EntityRef {
                name: name.to_string(),
                span: Span::NONE,
            }];
        }
        let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
        match node.props.get_str(prop::FORMAT) {
            Some("jats") => vec![raw(content)],
            format => {
                let format = format.unwrap_or("unknown").to_string();
                self.warnings.push(FidelityWarning::new(
                    Severity::Major,
                    WarningKind::FeatureLost("raw-content".to_string()),
                    format!("dropped raw content in the format `{format}`"),
                ));
                Vec::new()
            }
        }
    }

    fn warn_unsupported(&mut self, kind: &str) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(kind.to_string()),
            format!("JATS has no equivalent of '{kind}'; keeping only its content"),
        ));
    }

    // ── Inlines ─────────────────────────────────────────────────────────────

    pub(super) fn inline(&mut self, node: &Node) -> Vec<JNode> {
        let mut attrs = self.common_attrs(node);
        self.check(node);
        let tag = node.props.get_str("jats:tag");
        let name = match node.kind.as_str() {
            node::TEXT => {
                let content = node.props.get_str(prop::CONTENT);
                return content.map(text).into_iter().collect();
            }
            node::SOFT_BREAK => return vec![text(" ")],
            node::EMPHASIS => "italic",
            node::STRONG => "bold",
            node::UNDERLINE => {
                if let Some(style) = node.props.get_str("jats:underline-style") {
                    attrs.set("underline-style", style);
                }
                "underline"
            }
            node::STRIKEOUT => "strike",
            node::SUBSCRIPT => "sub",
            node::SUPERSCRIPT => "sup",
            node::SMALL_CAPS => "sc",
            node::LINE_BREAK => "break",
            node::CODE => {
                let mut default = "monospace";
                if let Some(language) = node.props.get_str(prop::LANGUAGE) {
                    default = "code";
                    let name = node.props.get_str("jats:language-attr");
                    attrs.set(name.unwrap_or("language"), language);
                }
                let mut children = self.code(node);
                children.extend(self.inline_children(node));
                return vec![element(tag.unwrap_or(default), attrs.into_vec(), children)];
            }
            node::LINK => {
                let url = node.props.get_str(prop::URL).unwrap_or_default();
                let tag = link_tag(node);
                match tag {
                    "uri" => {}
                    "xref" => {
                        if let Some(ref_type) = node.props.get_str("jats:ref-type") {
                            attrs.set("ref-type", ref_type);
                        }
                        if let Some(rid) = url.strip_prefix('#') {
                            attrs.set("rid", rid);
                        }
                    }
                    _ => {
                        if node.props.contains(prop::URL) {
                            attrs.set("xlink:href", url);
                            let link_type = node.props.get_str("jats:ext-link-type");
                            if let Some(link_type) =
                                link_type.or((!node.props.contains("jats:tag")).then_some("uri"))
                            {
                                attrs.set("ext-link-type", link_type);
                            }
                        }
                        if let Some(title) = node.props.get_str(prop::TITLE) {
                            attrs.set("xlink:title", title);
                        }
                    }
                }
                tag
            }
            node::FOOTNOTE_REF => {
                attrs.set("ref-type", "fn");
                if let Some(id) = footnote_id(node) {
                    attrs.set("rid", &id);
                }
                "xref"
            }
            node::IMAGE => return vec![self.image(node, "inline-graphic")],
            "math_inline" => return vec![self.formula(node, "inline-formula", attrs)],
            node::RAW_INLINE => return self.raw(node),
            node::SPAN => match tag {
                Some(tag) => tag,
                None if attrs.is_empty() => return self.inline_children(node),
                None => "styled-content",
            },
            node::QUOTED => {
                let (open, close) = match node.props.get_str(prop::QUOTE_TYPE) {
                    Some("single") => ("\u{2018}", "\u{2019}"),
                    _ => ("\u{201c}", "\u{201d}"),
                };
                let mut out = vec![text(open)];
                out.extend(self.inline_children(node));
                out.push(text(close));
                return out;
            }
            kind if is_inline(node) => {
                self.warn_unsupported(kind);
                return self.inline_children(node);
            }
            _ => return self.block(node),
        };
        vec![element(name, attrs.into_vec(), self.inline_children(node))]
    }

    fn formula(&mut self, node: &Node, name: &str, attrs: Written<'_>) -> JNode {
        let mut children = Vec::new();
        let source = node.props.get_str("math:source").unwrap_or_default();
        let is_mathml = node.props.get_str("math:format") == Some("mathml");
        let source = match node.props.get_str("jats:root-xmlns") {
            // The reader added these. The root has them, unless the formula has been moved.
            Some(added)
                if self
                    .namespaces
                    .iter()
                    .fold(added.to_string(), |rest, a| {
                        rest.replace(&namespace_declaration(a), "")
                    })
                    .is_empty() =>
            {
                source.replacen(added, "", 1)
            }
            _ => source.to_string(),
        };
        let label = node.props.get_str(prop::LABEL);
        if let Some(xml) = node.props.get_str("jats:content-raw") {
            let kept = super::read::formula(name, &[], &kept_xml(xml));
            if kept.is_some_and(|kept| {
                kept.props.get_str("math:source") == Some(&source)
                    && kept.props.get_str(prop::LABEL) == label
            }) {
                return self.formula_element(node, name, attrs, vec![raw(xml)]);
            }
        }
        if let Some(label) = label {
            children.push(element("label", vec![], vec![text(label)]));
        }
        if !source.is_empty() {
            let math = if is_mathml {
                raw(&source)
            } else {
                let attrs = Written::kept("tex-math-attr", &node.props);
                element("tex-math", attrs.into_vec(), vec![text(source)])
            };
            children.push(match node.props.get_str("jats:alternatives-raw") {
                Some(others) => element("alternatives", vec![], vec![math, raw(others)]),
                None => math,
            });
        }
        self.formula_element(node, name, attrs, children)
    }

    fn formula_element(
        &mut self,
        node: &Node,
        name: &str,
        attrs: Written<'_>,
        mut children: Vec<JNode>,
    ) -> JNode {
        if node.props.get_bool("jats:bare") == Some(true) && children.len() == 1 {
            return children.remove(0);
        }
        element(name, attrs.into_vec(), children)
    }
}

/// The element for a link.
fn link_tag(node: &Node) -> &str {
    let is_internal = |url: &str| url.strip_prefix('#').is_some_and(is_name);
    match node.props.get_str("jats:tag") {
        Some(tag) => tag,
        None if node.props.get_str(prop::URL).is_some_and(is_internal) => "xref",
        None => "ext-link",
    }
}
