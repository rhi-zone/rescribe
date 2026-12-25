//! Translation between [`MmdDoc`](crate::MmdDoc) and rescribe's `Document`.
//!
//! MultiMarkdown's own constructs become `mmd:` nodes:
//!
//! | Node | Properties | Children |
//! |---|---|---|
//! | `mmd:citation` | `label`, `locator` (plain text) | the locator |
//! | `mmd:cross_reference` | `target` (plain text), `collapsed` | the target |
//! | `mmd:inline_citation`, `mmd:glossary_ref`, `mmd:abbreviation_ref`, `mmd:variable` | | the text |
//! | `mmd:citation_def`, `mmd:glossary_def`, `mmd:abbreviation_def` | `id` | the text |
//!
//! `md:` properties record how something was written, where there is a choice.

#[cfg(feature = "reader-ast")]
mod read {
    use std::collections::HashMap;

    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, ParseError, ParseOptions, PropValue,
        Properties, WarningKind,
    };
    use rescribe_std::{Node, node, prop};

    use crate::ast::*;

    /// Parse MultiMarkdown input into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse MultiMarkdown input into a document with options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = crate::parse_str(input);
        let mut warnings: Vec<_> = diagnostics
            .into_iter()
            .map(|d| {
                FidelityWarning::new(
                    rescribe_core::Severity::Minor,
                    WarningKind::FeatureLost(d.code.to_string()),
                    d.message,
                )
            })
            .collect();

        let mut metadata = Properties::new();
        for entry in &doc.metadata {
            if metadata.contains(&entry.key) {
                warnings.push(FidelityWarning::new(
                    rescribe_core::Severity::Minor,
                    WarningKind::FeatureLost("metadata".to_string()),
                    format!(
                        "metadata key {:?} is repeated; the last value is used",
                        entry.key
                    ),
                ));
            }
            metadata.set(entry.key.clone(), entry.value.clone());
        }
        if doc.front_matter.is_some() {
            warnings.push(FidelityWarning::new(
                rescribe_core::Severity::Minor,
                WarningKind::FeatureLost("front_matter".to_string()),
                "front matter is not MultiMarkdown metadata; kept as text in md:front_matter",
            ));
        }

        let content = root_props(&doc, Node::new(node::DOCUMENT)).children(blocks(&doc.blocks));
        let document = Document::new()
            .with_content(content)
            .with_metadata(metadata);
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    /// What has no node of its own is kept in properties of the root.
    fn root_props(doc: &MmdDoc, mut root: Node) -> Node {
        if !doc.metadata.is_empty() {
            // Properties have no order.
            let keys = doc
                .metadata
                .iter()
                .map(|e| PropValue::String(e.key.clone()));
            root = root.prop("mmd:metadata_keys", PropValue::List(keys.collect()));
        }
        if doc.metadata_style == MetadataStyle::Delimited {
            root = root.prop("mmd:metadata_style", "delimited");
        }
        if let Some(front_matter) = &doc.front_matter {
            let format = match front_matter.kind {
                FrontMatterKind::Yaml => "yaml",
                FrontMatterKind::Toml => "toml",
            };
            root = root
                .prop("md:front_matter_format", format)
                .prop("md:front_matter", front_matter.content.clone());
        }
        if !doc.link_defs.is_empty() {
            let defs = doc.link_defs.iter().map(|def| {
                let mut map = HashMap::from([
                    ("label".to_string(), PropValue::String(def.label.clone())),
                    ("url".to_string(), PropValue::String(def.url.clone())),
                ]);
                if let Some(title) = &def.title {
                    map.insert("title".to_string(), PropValue::String(title.clone()));
                }
                PropValue::Map(map)
            });
            root = root.prop("md:link_definitions", PropValue::List(defs.collect()));
        }
        root
    }

    fn spanned(mut node: Node, span: Span) -> Node {
        if span != Span::NONE {
            node.span = Some(rescribe_core::Span {
                start: span.start,
                end: span.end,
            });
        }
        node
    }

    fn blocks(blocks: &[MmdBlock]) -> Vec<Node> {
        blocks.iter().map(block).collect()
    }

    fn block(block: &MmdBlock) -> Node {
        let (node, span) = match block {
            MmdBlock::Paragraph { inlines: c, span } => {
                (Node::new(node::PARAGRAPH).children(inlines(c)), span)
            }
            MmdBlock::Heading {
                level,
                style,
                inlines: c,
                anchor,
                span,
            } => {
                let mut heading = Node::new(node::HEADING)
                    .prop(prop::LEVEL, i64::from(*level))
                    .children(inlines(c));
                if *style == HeadingStyle::Setext {
                    heading = heading.prop(prop::MD_HEADING_STYLE, "setext");
                }
                if let Some(anchor) = anchor {
                    heading = heading.prop(prop::ID, anchor.clone());
                }
                (heading, span)
            }
            MmdBlock::CodeBlock {
                language,
                content,
                style,
                span,
            } => {
                let mut code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
                if let Some(language) = language {
                    code = code.prop(prop::LANGUAGE, language.clone());
                }
                code = match style {
                    CodeBlockStyle::Backticks => code,
                    CodeBlockStyle::Tildes => code.prop(prop::MD_FENCE_CHAR, "~"),
                    CodeBlockStyle::Indented => code.prop("md:code_block_style", "indented"),
                };
                (code, span)
            }
            MmdBlock::HtmlBlock { content, span } => (
                Node::new(node::RAW_BLOCK)
                    .prop(prop::FORMAT, "html")
                    .prop(prop::CONTENT, content.clone()),
                span,
            ),
            MmdBlock::Blockquote { blocks: c, span } => {
                (Node::new(node::BLOCKQUOTE).children(blocks(c)), span)
            }
            MmdBlock::List {
                kind,
                items,
                tight,
                span,
            } => {
                let list = Node::new(node::LIST)
                    .prop(prop::TIGHT, *tight)
                    .children(items.iter().map(list_item));
                let list = match kind {
                    ListKind::Unordered { marker } => list
                        .prop(prop::ORDERED, false)
                        .prop(prop::MD_LIST_MARKER, marker.to_string()),
                    ListKind::Ordered { start, marker } => list
                        .prop(prop::ORDERED, true)
                        .prop(prop::START, *start as i64)
                        .prop(
                            prop::MD_LIST_MARKER,
                            match marker {
                                OrderedMarker::Period => ".",
                                OrderedMarker::Paren => ")",
                            },
                        ),
                };
                (list, span)
            }
            MmdBlock::ThematicBreak { marker, span } => (
                Node::new(node::HORIZONTAL_RULE).prop(
                    prop::MD_BREAK_CHAR,
                    match marker {
                        ThematicBreakMarker::Hyphen => "-",
                        ThematicBreakMarker::Asterisk => "*",
                        ThematicBreakMarker::Underscore => "_",
                    },
                ),
                span,
            ),
            MmdBlock::Table {
                alignments,
                head,
                rows,
                span,
            } => {
                let alignments: Vec<_> = alignments
                    .iter()
                    .map(|a| match a {
                        ColumnAlignment::None => "none",
                        ColumnAlignment::Left => "left",
                        ColumnAlignment::Center => "center",
                        ColumnAlignment::Right => "right",
                    })
                    .collect();
                let table = Node::new(node::TABLE)
                    .prop("column_alignments", alignments.join(","))
                    .child(table_row(head, node::TABLE_HEADER))
                    .children(rows.iter().map(|row| table_row(row, node::TABLE_CELL)));
                (table, span)
            }
            MmdBlock::FootnoteDefinition {
                label,
                blocks: c,
                span,
            } => (
                Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::ID, label.clone())
                    .prop(prop::LABEL, label.clone())
                    .children(blocks(c)),
                span,
            ),
            MmdBlock::DefinitionList { items, tight, span } => {
                let mut list = Node::new(node::DEFINITION_LIST).prop(prop::TIGHT, *tight);
                for item in items {
                    list = list
                        .child(Node::new(node::DEFINITION_TERM).children(inlines(&item.term)))
                        .children(
                            item.definitions
                                .iter()
                                .map(|d| Node::new(node::DEFINITION_DESC).children(blocks(d))),
                        );
                }
                (list, span)
            }
            MmdBlock::NoteDefinition {
                kind,
                label,
                content,
                span,
            } => (
                Node::new(super::definition_kind(*kind))
                    .prop(prop::ID, label.clone())
                    .children(inlines(content)),
                span,
            ),
        };
        spanned(node, *span)
    }

    fn list_item(item: &MmdListItem) -> Node {
        let mut node = Node::new(node::LIST_ITEM).children(blocks(&item.blocks));
        if let Some(checked) = item.checked {
            node = node.prop(prop::CHECKED, checked);
        }
        spanned(node, item.span)
    }

    fn table_row(row: &MmdTableRow, cell_kind: &str) -> Node {
        let cells = row.cells.iter().map(|cell| {
            spanned(
                Node::new(cell_kind).children(inlines(&cell.inlines)),
                cell.span,
            )
        });
        spanned(Node::new(node::TABLE_ROW).children(cells), row.span)
    }

    fn inlines(inlines: &[MmdInline]) -> Vec<Node> {
        inlines.iter().map(inline).collect()
    }

    /// Children for a node that has the plain text of `content` as a property:
    /// none, unless there is more to it.
    fn unless_plain(node: Node, content: &[MmdInline]) -> Node {
        match content {
            [] | [MmdInline::Text { .. }] => node,
            content => node.children(inlines(content)),
        }
    }

    fn inline(inline: &MmdInline) -> Node {
        let (node, span) = match inline {
            MmdInline::Text { content, span } => (
                Node::new(node::TEXT).prop(prop::CONTENT, content.clone()),
                span,
            ),
            MmdInline::SoftBreak { span } => (Node::new(node::SOFT_BREAK), span),
            MmdInline::HardBreak { style, span } => {
                let mut node = Node::new(node::LINE_BREAK);
                if *style == HardBreakStyle::Backslash {
                    node = node.prop(prop::MD_BREAK_CHAR, "\\");
                }
                (node, span)
            }
            MmdInline::Emphasis {
                marker,
                inlines: c,
                span,
            } => {
                let mut node = Node::new(node::EMPHASIS).children(inlines(c));
                if *marker == EmphasisMarker::Underscore {
                    node = node.prop(prop::MD_EMPHASIS_MARKER, "_");
                }
                (node, span)
            }
            MmdInline::Strong {
                marker,
                inlines: c,
                span,
            } => {
                let mut node = Node::new(node::STRONG).children(inlines(c));
                if *marker == EmphasisMarker::Underscore {
                    node = node.prop(prop::MD_STRONG_MARKER, "__");
                }
                (node, span)
            }
            MmdInline::Strikethrough { inlines: c, span } => {
                (Node::new(node::STRIKEOUT).children(inlines(c)), span)
            }
            MmdInline::Superscript {
                style,
                inlines: c,
                span,
            } => (script(node::SUPERSCRIPT, *style, c), span),
            MmdInline::Subscript {
                style,
                inlines: c,
                span,
            } => (script(node::SUBSCRIPT, *style, c), span),
            MmdInline::Code { content, span } => (
                Node::new(node::CODE).prop(prop::CONTENT, content.clone()),
                span,
            ),
            MmdInline::HtmlInline { content, span } => (
                Node::new(node::RAW_INLINE)
                    .prop(prop::FORMAT, "html")
                    .prop(prop::CONTENT, content.clone()),
                span,
            ),
            MmdInline::Link {
                inlines: c,
                url,
                title,
                kind,
                span,
            } => (
                link(node::LINK, url, title.as_deref(), kind).children(inlines(c)),
                span,
            ),
            MmdInline::Image {
                inlines: c,
                url,
                title,
                kind,
                span,
            } => {
                let node =
                    link(node::IMAGE, url, title.as_deref(), kind).prop(prop::ALT, plain_text(c));
                (unless_plain(node, c), span)
            }
            MmdInline::FootnoteReference { label, span } => (
                Node::new(node::FOOTNOTE_REF)
                    .prop(prop::ID, label.clone())
                    .prop(prop::LABEL, label.clone()),
                span,
            ),
            MmdInline::InlineMath {
                source,
                style,
                span,
            } => (math("math_inline", source, *style), span),
            MmdInline::DisplayMath {
                source,
                style,
                span,
            } => (math("math_display", source, *style), span),
            MmdInline::Citation {
                locator,
                label,
                span,
            } => {
                let mut node = Node::new("mmd:citation").prop("label", label.clone());
                if !locator.is_empty() {
                    node = node.prop("locator", plain_text(locator));
                }
                (node.children(inlines(locator)), span)
            }
            MmdInline::Note {
                kind,
                inlines: c,
                span,
            } => (
                Node::new(super::reference_kind(*kind)).children(inlines(c)),
                span,
            ),
            MmdInline::CrossReference {
                inlines: c,
                collapsed,
                span,
            } => {
                let node = Node::new("mmd:cross_reference")
                    .prop("target", plain_text(c))
                    .prop("collapsed", *collapsed);
                (node.children(inlines(c)), span)
            }
        };
        spanned(node, *span)
    }

    fn math(kind: &str, source: &str, style: MathStyle) -> Node {
        let node = Node::new(kind)
            .prop(prop::CONTENT, source)
            .prop("math:format", "latex")
            .prop("math:source", source);
        match style {
            MathStyle::Dollars => node,
            MathStyle::Backslashes => node.prop("mmd:math_style", "backslashes"),
        }
    }

    fn script(kind: &str, style: ScriptStyle, content: &[MmdInline]) -> Node {
        let node = Node::new(kind).children(inlines(content));
        match style {
            ScriptStyle::Delimited => node,
            ScriptStyle::Bare => node.prop("mmd:script_style", "bare"),
        }
    }

    fn link(node_kind: &str, url: &str, title: Option<&str>, kind: &LinkKind) -> Node {
        let mut node = Node::new(node_kind).prop(prop::URL, url);
        if let Some(title) = title {
            node = node.prop(prop::TITLE, title);
        }
        let (kind, label) = match kind {
            LinkKind::Inline => return node,
            LinkKind::Autolink => return node.prop("md:link_kind", "autolink"),
            LinkKind::Full { label } => ("full", label),
            LinkKind::Collapsed { label } => ("collapsed", label),
            LinkKind::Shortcut { label } => ("shortcut", label),
        };
        node.prop("md:link_kind", kind)
            .prop("md:link_label", label.clone())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn children(input: &str) -> Vec<Node> {
            parse(input).unwrap().value.content.children
        }

        #[test]
        fn metadata() {
            let doc = parse("Title: My Document\nAuthor: Jane Doe\n\n# Heading\n")
                .unwrap()
                .value;
            assert_eq!(doc.metadata.get_str("Title"), Some("My Document"));
            assert_eq!(doc.content.children.len(), 1);
        }

        #[test]
        fn citations() {
            let nodes = children("See[p. 23][#Doe:2006].\n\n[#Doe:2006]: John Doe.\n");
            let citation = &nodes[0].children[1];
            assert_eq!(citation.kind.as_str(), "mmd:citation");
            assert_eq!(citation.props.get_str("locator"), Some("p. 23"));
            assert_eq!(nodes[1].kind.as_str(), "mmd:citation_def");
        }

        #[test]
        fn cross_references() {
            let nodes = children("### Overview [label] ###\n\nSee [*the* label] above.\n");
            assert_eq!(nodes[0].props.get_str(prop::ID), Some("label"));
            let reference = &nodes[1].children[1];
            assert_eq!(reference.props.get_str("target"), Some("the label"));
            assert_eq!(reference.children.len(), 2);
            let plain = &children("See [Overview] above.\n")[0].children[1];
            assert_eq!(
                plain.children[0].props.get_str(prop::CONTENT),
                Some("Overview")
            );
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use std::collections::HashSet;

    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        WarningKind,
    };
    use rescribe_format_api::Emit as _;
    use rescribe_std::{node, prop};

    use crate::ast::*;

    /// Emit a document as MultiMarkdown.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as MultiMarkdown with options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let root = &doc.content;
        let link_defs = link_defs(root);
        let mut context = Context {
            footnote_labels: footnote_labels(root),
            link_labels: link_defs
                .iter()
                .map(|def| normalize_label(&def.label))
                .collect(),
            ..Context::default()
        };
        let metadata = context.metadata(doc);
        let mut blocks = context.blocks(&root.children);
        blocks.append(&mut context.footnotes);
        if !metadata.is_empty() && root.props.contains("md:front_matter") {
            context.lost(
                WarningKind::FeatureLost("front_matter".to_string()),
                "a document can't have both metadata and front matter; the latter is dropped"
                    .to_string(),
            );
        }
        let front_matter = root
            .props
            .get_str("md:front_matter")
            .filter(|_| metadata.is_empty())
            .map(|content| FrontMatter {
                kind: match root.props.get_str("md:front_matter_format") {
                    Some("toml") => FrontMatterKind::Toml,
                    _ => FrontMatterKind::Yaml,
                },
                content: content.to_string(),
                span: Span::NONE,
            });
        let metadata_style = match root.props.get_str("mmd:metadata_style") {
            _ if metadata.is_empty() => MetadataStyle::None,
            Some("delimited") => MetadataStyle::Delimited,
            _ => MetadataStyle::Bare,
        };
        let mmd = MmdDoc {
            metadata,
            metadata_style,
            front_matter,
            blocks,
            link_defs,
        };
        Ok(ConversionResult::with_warnings(
            mmd.emit(),
            context.warnings,
        ))
    }

    fn link_defs(root: &Node) -> Vec<LinkDef> {
        let Some(PropValue::List(defs)) = root.props.get("md:link_definitions") else {
            return Vec::new();
        };
        defs.iter()
            .filter_map(|def| {
                let PropValue::Map(def) = def else {
                    return None;
                };
                let get = |key: &str| match def.get(key) {
                    Some(PropValue::String(value)) => Some(value.clone()),
                    _ => None,
                };
                Some(LinkDef {
                    label: get("label")?,
                    url: get("url")?,
                    title: get("title"),
                    span: Span::NONE,
                })
            })
            .collect()
    }

    fn text_prop(node: &Node, key: &str) -> String {
        node.props.get_str(key).unwrap_or_default().to_string()
    }

    /// The labels of all footnotes that have one.
    fn footnote_labels(root: &Node) -> HashSet<String> {
        let mut labels = HashSet::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if matches!(node.kind.as_str(), node::FOOTNOTE_DEF | node::FOOTNOTE_REF) {
                labels.insert(footnote_label(node));
            }
            stack.extend(&node.children);
        }
        labels
    }

    /// Whether nodes can be between carets: they can't have spaces, brackets or
    /// another superscript.
    fn fits_superscript(nodes: &[Node]) -> bool {
        !nodes.is_empty()
            && nodes.iter().all(|node| match node.kind.as_str() {
                node::TEXT => {
                    let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
                    !content.is_empty() && !content.contains(char::is_whitespace)
                }
                node::EMPHASIS | node::STRONG | node::STRIKEOUT | node::SUBSCRIPT => {
                    fits_superscript(&node.children)
                }
                node::CODE | node::LINK | node::IMAGE | node::RAW_INLINE | "math_inline" => true,
                _ => false,
            })
    }

    fn math_style(node: &Node) -> MathStyle {
        // Only what the parser can have read.
        let source = math_source(node);
        match node.props.get_str("mmd:math_style") {
            Some("backslashes") if !source.is_empty() && !source.contains('$') => {
                MathStyle::Backslashes
            }
            _ => MathStyle::Dollars,
        }
    }

    fn math_source(node: &Node) -> String {
        let source = node.props.get_str("math:source");
        source
            .or_else(|| node.props.get_str(prop::CONTENT))
            .unwrap_or_default()
            .to_string()
    }

    fn footnote_label(node: &Node) -> String {
        let label = node.props.get_str(prop::ID).filter(|l| !l.is_empty());
        label
            .or_else(|| node.props.get_str(prop::LABEL))
            .unwrap_or_default()
            .to_string()
    }

    fn text(content: impl Into<String>) -> MmdInline {
        MmdInline::Text {
            content: content.into(),
            span: Span::NONE,
        }
    }

    /// Kinds that take part in running text. Anything else is a block.
    fn is_inline(node: &Node) -> bool {
        // A footnote definition without a label is a footnote given in place.
        if node.kind.as_str() == node::FOOTNOTE_DEF {
            return footnote_label(node).is_empty();
        }
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::EMPHASIS
                | node::STRONG
                | node::STRIKEOUT
                | node::UNDERLINE
                | node::SUPERSCRIPT
                | node::SUBSCRIPT
                | node::CODE
                | node::LINK
                | node::IMAGE
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | "math_inline"
                | "math_block"
                | "math_display"
                | "mmd:citation"
                | "mmd:cross_reference"
                | "mmd:inline_citation"
                | "mmd:glossary_ref"
                | "mmd:abbreviation_ref"
                | "mmd:variable"
        )
    }

    #[derive(Default)]
    struct Context {
        warnings: Vec<FidelityWarning>,
        /// Definitions of footnotes that were given in place.
        footnotes: Vec<MmdBlock>,
        footnote_labels: HashSet<String>,
        /// Properties that a warning was given for.
        lost_props: HashSet<String>,
        /// Labels that have a link definition.
        link_labels: HashSet<String>,
    }

    impl Context {
        fn lost(&mut self, kind: WarningKind, message: String) {
            self.warnings.push(FidelityWarning::new(
                rescribe_core::Severity::Minor,
                kind,
                message,
            ));
        }

        fn unsupported(&mut self, node: &Node) {
            let kind = node.kind.as_str().to_string();
            let message = format!("MultiMarkdown has no {kind:?}; only its content is kept");
            self.lost(WarningKind::UnsupportedNode(kind), message);
        }

        /// Warn about presentation that MultiMarkdown can't express, once for each
        /// property.
        fn check_props(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            let has_id = matches!(
                kind,
                node::HEADING | node::FOOTNOTE_DEF | node::FOOTNOTE_REF
            ) || kind.starts_with("mmd:");
            for (key, _) in node.props.iter() {
                let lost = ["style:", "layout:", "html:"]
                    .iter()
                    .any(|prefix| key.starts_with(prefix))
                    || key == "class"
                    || key == prop::ID && !has_id;
                if lost && self.lost_props.insert(key.clone()) {
                    self.lost(
                        WarningKind::FeatureLost(key.clone()),
                        format!("MultiMarkdown can't express {key:?} of {kind:?}; dropped"),
                    );
                }
            }
        }

        fn metadata(&mut self, doc: &Document) -> Vec<MetadataEntry> {
            let order: Vec<&str> = match doc.content.props.get("mmd:metadata_keys") {
                Some(PropValue::List(keys)) => keys
                    .iter()
                    .filter_map(|key| match key {
                        PropValue::String(key) => Some(key.as_str()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let mut entries: Vec<_> = doc.metadata.iter().collect();
            entries.sort_by_key(|(key, _)| {
                let at = order.iter().position(|k| k == key);
                (at.unwrap_or(usize::MAX), key.as_str())
            });
            let mut metadata = Vec::new();
            for (key, value) in entries {
                let value = match value {
                    PropValue::String(value) => Some(value.clone()),
                    PropValue::Int(value) => Some(value.to_string()),
                    PropValue::Float(value) => Some(value.to_string()),
                    PropValue::Bool(value) => Some(value.to_string()),
                    PropValue::List(_) | PropValue::Map(_) => None,
                };
                let valid_key =
                    crate::metadata::is_key(key.as_bytes()) && key.trim().len() == key.len();
                if let Some(value) = &value
                    && value.split('\n').skip(1).any(|line| line.trim().is_empty())
                {
                    self.lost(
                        WarningKind::FeatureLost("metadata".to_string()),
                        format!("blank lines in the metadata value of {key:?} are dropped"),
                    );
                }
                match value.filter(|_| valid_key) {
                    Some(value) => metadata.push(MetadataEntry {
                        key: key.clone(),
                        value,
                        span: Span::NONE,
                    }),
                    None => self.lost(
                        WarningKind::FeatureLost("metadata".to_string()),
                        format!("MultiMarkdown metadata can't hold {key:?}; dropped"),
                    ),
                }
            }
            metadata
        }

        /// Runs of inlines among blocks become paragraphs.
        fn blocks(&mut self, nodes: &[Node]) -> Vec<MmdBlock> {
            let mut blocks = Vec::new();
            for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if run.first().is_some_and(is_inline) {
                    blocks.push(MmdBlock::Paragraph {
                        inlines: self.inlines(run),
                        span: Span::NONE,
                    });
                } else {
                    for node in run {
                        self.block(node, &mut blocks);
                    }
                }
            }
            blocks
        }

        fn block(&mut self, n: &Node, out: &mut Vec<MmdBlock>) {
            self.check_props(n);
            let span = Span::NONE;
            let style = |key| n.props.get_str(key);
            let block = match n.kind.as_str() {
                node::PARAGRAPH => MmdBlock::Paragraph {
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::HEADING => MmdBlock::Heading {
                    level: n.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u8,
                    style: match style(prop::MD_HEADING_STYLE) {
                        Some("setext") => HeadingStyle::Setext,
                        _ => HeadingStyle::Atx,
                    },
                    inlines: self.inlines(&n.children),
                    anchor: n
                        .props
                        .get_str(prop::ID)
                        .filter(|id| !id.trim().is_empty())
                        .map(str::to_string),
                    span,
                },
                node::CODE_BLOCK => MmdBlock::CodeBlock {
                    language: n.props.get_str(prop::LANGUAGE).map(str::to_string),
                    content: text_prop(n, prop::CONTENT),
                    style: if style("md:code_block_style") == Some("indented") {
                        CodeBlockStyle::Indented
                    } else if style(prop::MD_FENCE_CHAR) == Some("~") {
                        CodeBlockStyle::Tildes
                    } else {
                        CodeBlockStyle::Backticks
                    },
                    span,
                },
                node::RAW_BLOCK => {
                    self.check_raw(n);
                    MmdBlock::HtmlBlock {
                        content: text_prop(n, prop::CONTENT),
                        span,
                    }
                }
                node::BLOCKQUOTE => MmdBlock::Blockquote {
                    blocks: self.blocks(&n.children),
                    span,
                },
                node::LIST => self.list(n),
                node::HORIZONTAL_RULE => MmdBlock::ThematicBreak {
                    marker: match style(prop::MD_BREAK_CHAR) {
                        Some("*") => ThematicBreakMarker::Asterisk,
                        Some("_") => ThematicBreakMarker::Underscore,
                        _ => ThematicBreakMarker::Hyphen,
                    },
                    span,
                },
                node::TABLE => self.table(n, out),
                node::FOOTNOTE_DEF => MmdBlock::FootnoteDefinition {
                    label: footnote_label(n),
                    blocks: self.blocks(&n.children),
                    span,
                },
                node::DEFINITION_LIST => self.definition_list(n),
                "mmd:citation_def" | "mmd:glossary_def" | "mmd:abbreviation_def" => {
                    MmdBlock::NoteDefinition {
                        kind: match n.kind.as_str() {
                            "mmd:glossary_def" => NoteKind::Glossary,
                            "mmd:abbreviation_def" => NoteKind::Abbreviation,
                            _ => NoteKind::Citation,
                        },
                        label: text_prop(n, prop::ID),
                        content: self.inlines(&n.children),
                        span,
                    }
                }
                _ => {
                    self.unsupported(n);
                    let content = n.props.get_str(prop::CONTENT);
                    if let Some(content) = content.filter(|_| n.children.is_empty()) {
                        out.push(MmdBlock::Paragraph {
                            inlines: vec![text(content)],
                            span,
                        });
                    }
                    out.extend(self.blocks(&n.children));
                    return;
                }
            };
            out.push(block);
        }

        fn list(&mut self, n: &Node) -> MmdBlock {
            let marker = n.props.get_str(prop::MD_LIST_MARKER).unwrap_or_default();
            let kind = if n.props.get_bool(prop::ORDERED).unwrap_or(false) {
                let start = n.props.get_int(prop::START).unwrap_or(1);
                ListKind::Ordered {
                    start: u64::try_from(start).unwrap_or(1),
                    marker: match marker {
                        ")" => OrderedMarker::Paren,
                        _ => OrderedMarker::Period,
                    },
                }
            } else {
                ListKind::Unordered {
                    marker: marker.chars().next().unwrap_or('-'),
                }
            };
            let items = n
                .children
                .iter()
                .map(|item| {
                    self.check_props(item);
                    let is_item = item.kind.as_str() == node::LIST_ITEM;
                    MmdListItem {
                        blocks: self.blocks(if is_item {
                            &item.children
                        } else {
                            std::slice::from_ref(item)
                        }),
                        span: Span::NONE,
                        checked: item.props.get_bool(prop::CHECKED),
                    }
                })
                .collect();
            MmdBlock::List {
                kind,
                items,
                tight: n.props.get_bool(prop::TIGHT).unwrap_or(true),
                span: Span::NONE,
            }
        }

        /// What isn't a row, such as a caption, goes to `before`.
        fn table(&mut self, n: &Node, before: &mut Vec<MmdBlock>) -> MmdBlock {
            let mut rows = Vec::new();
            for child in &n.children {
                match child.kind.as_str() {
                    node::TABLE_ROW => rows.push(self.table_row(child)),
                    node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                        rows.extend(child.children.iter().map(|row| self.table_row(row)));
                    }
                    _ => {
                        self.unsupported(child);
                        before.extend(self.blocks(&child.children));
                    }
                }
            }
            let columns = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
            let mut alignments: Vec<_> = n
                .props
                .get_str("column_alignments")
                .unwrap_or_default()
                .split(',')
                .map(|alignment| match alignment {
                    "left" => ColumnAlignment::Left,
                    "center" => ColumnAlignment::Center,
                    "right" => ColumnAlignment::Right,
                    _ => ColumnAlignment::None,
                })
                .collect();
            alignments.resize(columns, ColumnAlignment::None);
            let mut rows = rows.into_iter();
            let mut head = rows.next().unwrap_or(MmdTableRow {
                cells: Vec::new(),
                span: Span::NONE,
            });
            // The header sets the number of columns; more cells are ignored.
            head.cells.resize(
                columns,
                MmdTableCell {
                    inlines: Vec::new(),
                    span: Span::NONE,
                },
            );
            MmdBlock::Table {
                alignments,
                head,
                rows: rows.collect(),
                span: Span::NONE,
            }
        }

        fn table_row(&mut self, n: &Node) -> MmdTableRow {
            let cells = n.children.iter().map(|cell| {
                self.check_props(cell);
                for span in ["colspan", "rowspan"] {
                    if cell.props.get_int(span).is_some_and(|n| n > 1) {
                        self.lost(
                            WarningKind::FeatureLost(span.to_string()),
                            format!("table cell {span} is not written"),
                        );
                    }
                }
                MmdTableCell {
                    inlines: self.inlines(&cell.children),
                    span: Span::NONE,
                }
            });
            MmdTableRow {
                cells: cells.collect(),
                span: Span::NONE,
            }
        }

        fn definition_list(&mut self, n: &Node) -> MmdBlock {
            let mut items: Vec<MmdDefinitionListItem> = Vec::new();
            for child in &n.children {
                if child.kind.as_str() == node::DEFINITION_TERM {
                    items.push(MmdDefinitionListItem {
                        term: self.inlines(&child.children),
                        definitions: Vec::new(),
                        span: Span::NONE,
                    });
                    continue;
                }
                if child.kind.as_str() != node::DEFINITION_DESC {
                    self.unsupported(child);
                }
                let definition = self.blocks(&child.children);
                match items.last_mut() {
                    Some(item) => item.definitions.push(definition),
                    None => items.push(MmdDefinitionListItem {
                        term: Vec::new(),
                        definitions: vec![definition],
                        span: Span::NONE,
                    }),
                }
            }
            MmdBlock::DefinitionList {
                items,
                tight: n.props.get_bool(prop::TIGHT).unwrap_or(true),
                span: Span::NONE,
            }
        }

        fn check_raw(&mut self, n: &Node) {
            let format = n.props.get_str(prop::FORMAT).unwrap_or("html");
            if format != "html" {
                self.lost(
                    WarningKind::FeatureLost("raw_format".to_string()),
                    format!("raw {format} is written as it is, as if it were HTML"),
                );
            }
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<MmdInline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            out
        }

        /// The children of a node made by `unless_plain`, or else its text.
        fn content_or(&mut self, n: &Node, plain: &str) -> Vec<MmdInline> {
            match n.props.get_str(plain).filter(|p| !p.is_empty()) {
                Some(plain) if n.children.is_empty() => vec![text(plain)],
                _ => self.inlines(&n.children),
            }
        }

        fn inline(&mut self, n: &Node, out: &mut Vec<MmdInline>) {
            self.check_props(n);
            let span = Span::NONE;
            let marker = |key, underscore| {
                if n.props.get_str(key) == Some(underscore) {
                    EmphasisMarker::Underscore
                } else {
                    EmphasisMarker::Asterisk
                }
            };
            let script = match n.props.get_str("mmd:script_style") {
                Some("bare") => ScriptStyle::Bare,
                _ => ScriptStyle::Delimited,
            };
            let inline = match n.kind.as_str() {
                node::TEXT => text(text_prop(n, prop::CONTENT)),
                node::SOFT_BREAK => MmdInline::SoftBreak { span },
                node::LINE_BREAK => MmdInline::HardBreak {
                    style: match n.props.get_str(prop::MD_BREAK_CHAR) {
                        Some("\\") => HardBreakStyle::Backslash,
                        _ => HardBreakStyle::Spaces,
                    },
                    span,
                },
                node::EMPHASIS => MmdInline::Emphasis {
                    marker: marker(prop::MD_EMPHASIS_MARKER, "_"),
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::STRONG => MmdInline::Strong {
                    marker: marker(prop::MD_STRONG_MARKER, "__"),
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::STRIKEOUT => MmdInline::Strikethrough {
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::SUPERSCRIPT if !fits_superscript(&n.children) => {
                    self.lost(
                        WarningKind::FeatureLost("superscript".to_string()),
                        "a superscript with spaces or brackets is written as HTML".to_string(),
                    );
                    let html = |content: &str| MmdInline::HtmlInline {
                        content: content.to_string(),
                        span,
                    };
                    out.push(html("<sup>"));
                    out.extend(self.inlines(&n.children));
                    html("</sup>")
                }
                node::SUPERSCRIPT => MmdInline::Superscript {
                    style: script,
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::SUBSCRIPT => MmdInline::Subscript {
                    style: script,
                    inlines: self.inlines(&n.children),
                    span,
                },
                node::CODE => MmdInline::Code {
                    content: text_prop(n, prop::CONTENT),
                    span,
                },
                node::RAW_INLINE => {
                    self.check_raw(n);
                    MmdInline::HtmlInline {
                        content: text_prop(n, prop::CONTENT),
                        span,
                    }
                }
                node::LINK => MmdInline::Link {
                    inlines: self.inlines(&n.children),
                    url: text_prop(n, prop::URL),
                    title: n.props.get_str(prop::TITLE).map(str::to_string),
                    kind: self.link_kind(n),
                    span,
                },
                node::IMAGE => MmdInline::Image {
                    inlines: self.content_or(n, prop::ALT),
                    url: text_prop(n, prop::URL),
                    title: n.props.get_str(prop::TITLE).map(str::to_string),
                    kind: self.link_kind(n),
                    span,
                },
                node::FOOTNOTE_REF => MmdInline::FootnoteReference {
                    label: footnote_label(n),
                    span,
                },
                // Formats with footnotes in place have the definition here.
                node::FOOTNOTE_DEF => {
                    let mut label = footnote_label(n);
                    if label.is_empty() {
                        label = (1..)
                            .map(|i| format!("fn{i}"))
                            .find(|label| !self.footnote_labels.contains(label))
                            .unwrap_or_default();
                        self.footnote_labels.insert(label.clone());
                    }
                    let blocks = self.blocks(&n.children);
                    self.footnotes.push(MmdBlock::FootnoteDefinition {
                        label: label.clone(),
                        blocks,
                        span,
                    });
                    MmdInline::FootnoteReference { label, span }
                }
                "math_inline" => MmdInline::InlineMath {
                    source: math_source(n),
                    style: math_style(n),
                    span,
                },
                "math_block" | "math_display" => MmdInline::DisplayMath {
                    source: math_source(n),
                    style: math_style(n),
                    span,
                },
                "mmd:citation" => MmdInline::Citation {
                    locator: self.content_or(n, "locator"),
                    label: text_prop(n, "label"),
                    span,
                },
                "mmd:cross_reference" => MmdInline::CrossReference {
                    inlines: self.content_or(n, "target"),
                    collapsed: n.props.get_bool("collapsed").unwrap_or(false),
                    span,
                },
                "mmd:inline_citation"
                | "mmd:glossary_ref"
                | "mmd:abbreviation_ref"
                | "mmd:variable" => MmdInline::Note {
                    kind: match n.kind.as_str() {
                        "mmd:glossary_ref" => NoteKind::Glossary,
                        "mmd:abbreviation_ref" => NoteKind::Abbreviation,
                        "mmd:variable" => NoteKind::Variable,
                        _ => NoteKind::Citation,
                    },
                    inlines: self.inlines(&n.children),
                    span,
                },
                // Table cells and items can hold paragraphs, which is no loss
                // unless there are several.
                node::PARAGRAPH => {
                    if !out.is_empty() {
                        self.lost(
                            WarningKind::FeatureLost("paragraphs".to_string()),
                            "paragraphs are joined where MultiMarkdown can only have one"
                                .to_string(),
                        );
                        out.push(MmdInline::SoftBreak { span });
                    }
                    return out.extend(self.inlines(&n.children));
                }
                _ => {
                    self.unsupported(n);
                    let content = n.props.get_str(prop::CONTENT);
                    if let Some(content) = content.filter(|_| n.children.is_empty()) {
                        out.push(text(content));
                    }
                    return out.extend(self.inlines(&n.children));
                }
            };
            out.push(inline);
        }

        /// A reference is only written if its definition will be.
        fn link_kind(&self, n: &Node) -> LinkKind {
            let label = n.props.get_str("md:link_label").map(str::to_string);
            let label = label.filter(|l| self.link_labels.contains(&normalize_label(l)));
            match (n.props.get_str("md:link_kind"), label) {
                (Some("autolink"), _) => LinkKind::Autolink,
                (Some("full"), Some(label)) => LinkKind::Full { label },
                (Some("collapsed"), Some(label)) => LinkKind::Collapsed { label },
                (Some("shortcut"), Some(label)) => LinkKind::Shortcut { label },
                _ => LinkKind::Inline,
            }
        }
    }

    fn normalize_label(label: &str) -> String {
        let words: Vec<_> = label.split_whitespace().collect();
        words.join(" ").to_lowercase()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn emit_nodes(nodes: Vec<Node>) -> String {
            let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(nodes));
            String::from_utf8(emit(&doc).unwrap().value).unwrap()
        }

        fn text_node(content: &str) -> Node {
            Node::new(node::TEXT).prop(prop::CONTENT, content)
        }

        #[test]
        #[cfg(feature = "reader-ast")]
        fn round_trips() {
            for input in [
                "---\nTitle: x\nAuthor: y\n---\n\nText\n",
                "Two\n===\n\n* a\n* b\n\n3) c\n4) d\n",
                "[a][b] [b][] [b] <http://c.d>\n\n[b]: /e \"f\"\n",
                "_a_ __b__ c\\\nd^2 e~f~ ~~g~~\n",
                "[*p*. 1][#a], [#b], [?c], [d *e*][]\n\n[#a]: f *g*\n",
                "| a | b |\n| :-- | --: |\n| ![*c* d](e) | f |\n",
                "~~~x\ny\n~~~\n\n    z\n\n***\n",
                "a[^1]\n\n[^1]: b\n",
                "\\\\[a^2\\\\] $b$ $$c$$ [\\#d]\n",
            ] {
                let doc = super::super::parse(input).unwrap().value;
                let output = String::from_utf8(emit(&doc).unwrap().value).unwrap();
                assert_eq!(output, input);
            }
        }

        #[test]
        fn footnote_in_place() {
            let note = Node::new(node::FOOTNOTE_DEF)
                .child(Node::new(node::PARAGRAPH).child(text_node("b")));
            let paragraph = Node::new(node::PARAGRAPH).child(text_node("a")).child(note);
            assert_eq!(emit_nodes(vec![paragraph]), "a[^fn1]\n\n[^fn1]: b\n");
        }

        #[test]
        fn footnote_labels_are_unique() {
            let note = |children| Node::new(node::FOOTNOTE_DEF).children(children);
            let paragraph = |children| Node::new(node::PARAGRAPH).children(children);
            let inner = note(vec![paragraph(vec![text_node("c")])]);
            let nodes = vec![
                paragraph(vec![
                    text_node("a"),
                    note(vec![paragraph(vec![text_node("b"), inner])]),
                ]),
                Node::new(node::FOOTNOTE_DEF)
                    .prop(prop::ID, "fn1")
                    .child(paragraph(vec![text_node("d")])),
            ];
            let output = emit_nodes(nodes);
            for part in ["a[^fn2]", "[^fn2]: b[^fn3]", "[^fn3]: c", "[^fn1]: d"] {
                assert!(output.contains(part), "{output:?}");
            }
        }

        #[test]
        fn losses_are_reported() {
            let superscript = Node::new(node::SUPERSCRIPT).child(text_node("a b"));
            let styled = Node::new(node::PARAGRAPH)
                .prop("style:align", "center")
                .child(superscript);
            let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(styled));
            let result = emit(&doc).unwrap();
            assert_eq!(result.value, b"<sup>a b</sup>\n");
            assert_eq!(result.warnings.len(), 2);
        }

        #[test]
        fn unknown_nodes_keep_their_content() {
            let nodes = vec![
                Node::new("x:block").child(Node::new(node::PARAGRAPH).child(text_node("a"))),
                Node::new(node::PARAGRAPH).child(Node::new("x:inline").child(text_node("b"))),
            ];
            assert_eq!(emit_nodes(nodes), "a\n\nb\n");
        }
    }
}

#[cfg(feature = "reader-ast")]
fn definition_kind(kind: crate::NoteKind) -> &'static str {
    match kind {
        crate::NoteKind::Citation => "mmd:citation_def",
        crate::NoteKind::Glossary => "mmd:glossary_def",
        crate::NoteKind::Abbreviation => "mmd:abbreviation_def",
        crate::NoteKind::Variable => "mmd:variable_def",
    }
}

#[cfg(feature = "reader-ast")]
fn reference_kind(kind: crate::NoteKind) -> &'static str {
    match kind {
        crate::NoteKind::Citation => "mmd:inline_citation",
        crate::NoteKind::Glossary => "mmd:glossary_ref",
        crate::NoteKind::Abbreviation => "mmd:abbreviation_ref",
        crate::NoteKind::Variable => "mmd:variable",
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
