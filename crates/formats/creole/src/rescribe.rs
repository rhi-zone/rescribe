//! Translation between [`CreoleDoc`](crate::CreoleDoc) and rescribe's
//! `Document`. Each direction also needs its reader or writer feature.
//!
//! Creole details without a cross-format meaning travel as properties:
//!
//! - `creole:marker` = `":"` on a blockquote written with colons
//! - `creole:same-line` = `true` on a description on its term's line
//! - `creole:link-syntax` = `"free"` on a free-standing URL, `"arrow"` on
//!   `[[description -> url]]`
//! - `creole:monospace` = `true` on a span for `##…##`
//!
//! Placeholders and plug-ins become `raw_inline` nodes with format `creole`.

#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
const RAW_FORMAT: &str = "creole";
#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
const MARKER: &str = "creole:marker";
#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
const SAME_LINE: &str = "creole:same-line";
#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
const LINK_SYNTAX: &str = "creole:link-syntax";
#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
const MONOSPACE: &str = "creole:monospace";

#[cfg(feature = "reader-ast")]
mod read {
    use super::{LINK_SYNTAX, MARKER, MONOSPACE, RAW_FORMAT, SAME_LINE};
    use crate::{Block, Inline, LinkSyntax, QuoteMarker};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
        Span, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse Creole markup.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse Creole markup with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (creole, diagnostics) = crate::parse(input);
        let root = Node::new(node::DOCUMENT).children(blocks(&creole.blocks));
        let warnings = diagnostics
            .into_iter()
            .filter(|d| d.severity != crate::Severity::Info)
            .map(|d| {
                let kind = WarningKind::Simplified(d.code.to_string());
                FidelityWarning::new(Severity::Minor, kind, d.message).at(convert_span(d.span))
            })
            .collect();
        let doc = Document::new().with_content(root);
        Ok(ConversionResult::with_warnings(doc, warnings))
    }

    fn convert_span(span: crate::Span) -> Span {
        Span {
            start: span.start,
            end: span.end,
        }
    }

    fn at(kind: &str, span: crate::Span) -> Node {
        Node::new(kind).span(convert_span(span))
    }

    fn blocks(blocks: &[Block]) -> Vec<Node> {
        blocks.iter().map(block).collect()
    }

    fn block(block: &Block) -> Node {
        let span = block.span();
        match block {
            Block::Paragraph { inlines: i, .. } => at(node::PARAGRAPH, span).children(inlines(i)),
            Block::Heading {
                level, inlines: i, ..
            } => at(node::HEADING, span)
                .prop(prop::LEVEL, i64::from(*level))
                .children(inlines(i)),
            Block::CodeBlock { content, .. } => {
                at(node::CODE_BLOCK, span).prop(prop::CONTENT, content.clone())
            }
            Block::Blockquote {
                marker, children, ..
            } => {
                let quote = at(node::BLOCKQUOTE, span).children(blocks(children));
                match marker {
                    QuoteMarker::Angle => quote,
                    QuoteMarker::Colon => quote.prop(MARKER, ":".to_string()),
                }
            }
            Block::List { ordered, items, .. } => {
                at(node::LIST, span).prop(prop::ORDERED, *ordered).children(
                    items
                        .iter()
                        .map(|item| at(node::LIST_ITEM, item.span).children(blocks(&item.blocks))),
                )
            }
            Block::Table { rows, .. } => at(node::TABLE, span).children(rows.iter().map(|row| {
                at(node::TABLE_ROW, row.span).children(row.cells.iter().map(|cell| {
                    let kind = if cell.is_header {
                        node::TABLE_HEADER
                    } else {
                        node::TABLE_CELL
                    };
                    at(kind, cell.span).children(inlines(&cell.inlines))
                }))
            })),
            Block::DefinitionList { items, .. } => {
                let mut children = Vec::new();
                for item in items {
                    children.push(
                        at(node::DEFINITION_TERM, item.term.span)
                            .children(inlines(&item.term.inlines)),
                    );
                    for desc in &item.descs {
                        let mut n =
                            at(node::DEFINITION_DESC, desc.span).children(inlines(&desc.inlines));
                        if desc.same_line {
                            n = n.prop(SAME_LINE, true);
                        }
                        children.push(n);
                    }
                }
                at(node::DEFINITION_LIST, span).children(children)
            }
            Block::HorizontalRule(_) => at(node::HORIZONTAL_RULE, span),
        }
    }

    fn inlines(inlines: &[Inline]) -> Vec<Node> {
        inlines.iter().map(inline).collect()
    }

    fn inline(inline: &Inline) -> Node {
        let span = inline.span();
        match inline {
            Inline::Text(s, _) => at(node::TEXT, span).prop(prop::CONTENT, s.clone()),
            Inline::Bold(children, _) => at(node::STRONG, span).children(inlines(children)),
            Inline::Italic(children, _) => at(node::EMPHASIS, span).children(inlines(children)),
            Inline::Monospace(children, _) => at(node::SPAN, span)
                .prop(MONOSPACE, true)
                .children(inlines(children)),
            Inline::Superscript(children, _) => {
                at(node::SUPERSCRIPT, span).children(inlines(children))
            }
            Inline::Subscript(children, _) => at(node::SUBSCRIPT, span).children(inlines(children)),
            Inline::Underline(children, _) => at(node::UNDERLINE, span).children(inlines(children)),
            Inline::Code(s, _) => at(node::CODE, span).prop(prop::CONTENT, s.clone()),
            Inline::Link {
                url,
                children,
                syntax,
                ..
            } => {
                let mut link = at(node::LINK, span).prop(prop::URL, url.clone());
                let name = match syntax {
                    LinkSyntax::Bracketed => None,
                    LinkSyntax::Free => Some("free"),
                    LinkSyntax::Arrow => Some("arrow"),
                };
                if let Some(name) = name {
                    link = link.prop(LINK_SYNTAX, name.to_string());
                }
                if children.is_empty() {
                    link.child(at(node::TEXT, span).prop(prop::CONTENT, url.clone()))
                } else {
                    link.children(inlines(children))
                }
            }
            Inline::Image { url, alt, .. } => {
                let image = at(node::IMAGE, span).prop(prop::URL, url.clone());
                match alt {
                    Some(alt) => image.prop(prop::ALT, alt.clone()),
                    None => image,
                }
            }
            Inline::LineBreak(_) => at(node::LINE_BREAK, span),
            Inline::SoftBreak(_) => at(node::SOFT_BREAK, span),
            Inline::Placeholder(s, _) => raw(format!("<<<{s}>>>"), span),
            Inline::Plugin(s, _) => raw(format!("<<{s}>>"), span),
        }
    }

    fn raw(content: String, span: crate::Span) -> Node {
        at(node::RAW_INLINE, span)
            .prop(prop::FORMAT, RAW_FORMAT.to_string())
            .prop(prop::CONTENT, content)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn children(input: &str) -> Vec<Node> {
            parse(input).unwrap().value.content.children
        }

        #[test]
        fn link_without_description_shows_its_url() {
            let para = &children("See [[http://a.b/]]\n")[0];
            let link = &para.children[1];
            assert_eq!(link.kind.as_str(), node::LINK);
            assert_eq!(link.props.get_str(prop::URL), Some("http://a.b/"));
            assert_eq!(
                link.children[0].props.get_str(prop::CONTENT),
                Some("http://a.b/")
            );
        }

        #[test]
        fn definition_list_is_flat() {
            let list = &children("; a: b\n: c\n; d\n")[0];
            let kinds: Vec<_> = list.children.iter().map(|c| c.kind.as_str()).collect();
            assert_eq!(
                kinds,
                [
                    node::DEFINITION_TERM,
                    node::DEFINITION_DESC,
                    node::DEFINITION_DESC,
                    node::DEFINITION_TERM
                ]
            );
        }

        #[test]
        fn malformed_markup_is_reported() {
            assert!(parse("a [[b\n").unwrap().has_warnings());
            assert!(!parse("a **b\n").unwrap().has_warnings());
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::{LINK_SYNTAX, MARKER, MONOSPACE, RAW_FORMAT, SAME_LINE};
    use crate::writer::{IMAGE, LINK, encode_url, fits_verbatim, splits_code};
    use crate::{
        Block, CreoleDoc, DefinitionDesc, DefinitionItem, DefinitionTerm, Emit as _, Inline,
        LinkSyntax, ListItem, QuoteMarker, TableCell, TableRow,
    };
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, Severity,
        WarningKind,
    };
    use rescribe_std::{node, prop};

    const NONE: crate::Span = crate::Span::NONE;

    /// Emit a document as Creole markup.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as Creole markup with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut to = Translator::default();
        to.lost_props(&doc.content, &[]);
        let blocks = to.blocks(&doc.content.children);
        to.lost_document_parts(doc);
        let output = CreoleDoc { blocks }.emit();
        Ok(ConversionResult::with_warnings(output, to.warnings))
    }

    fn is_inline(kind: &str) -> bool {
        matches!(
            kind,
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
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | node::SMALL_CAPS
                | node::ALL_CAPS
                | node::HIDDEN
                | node::QUOTED
                | node::CITE
                | "math_inline"
        )
    }

    fn content(node: &Node) -> &str {
        node.props.get_str(prop::CONTENT).unwrap_or_default()
    }

    #[derive(Default)]
    struct Translator {
        warnings: Vec<FidelityWarning>,
    }

    impl Translator {
        fn unsupported(&mut self, node: &Node, message: &str) {
            let kind = WarningKind::UnsupportedNode(node.kind.as_str().to_string());
            self.warnings
                .push(FidelityWarning::new(Severity::Major, kind, message));
        }

        fn simplified(&mut self, message: &str) {
            let kind = WarningKind::Simplified(message.to_string());
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }

        /// Report the properties of `node` that aren't among those `kept`.
        fn lost_props(&mut self, node: &Node, kept: &[&str]) {
            for (name, _) in node.props.iter() {
                if !kept.contains(&name.as_str()) {
                    let message = format!("Creole has no `{name}` on {}", node.kind.as_str());
                    self.lost_prop(name, message);
                }
            }
        }

        fn lost_prop(&mut self, name: &str, message: String) {
            let kind = WarningKind::UnsupportedProperty(name.to_string());
            self.warnings
                .push(FidelityWarning::new(Severity::Minor, kind, message));
        }

        fn lost_document_parts(&mut self, doc: &Document) {
            for (name, _) in doc.metadata.iter() {
                self.lost_prop(
                    name,
                    format!("Creole has no document metadata; `{name}` lost"),
                );
            }
            let mut resources: Vec<_> = doc.resources.keys().collect();
            resources.sort_by_key(|id| id.as_str());
            for id in resources {
                self.warnings.push(FidelityWarning::new(
                    Severity::Major,
                    WarningKind::ResourceFailed(id.clone()),
                    "Creole can't embed resources",
                ));
            }
        }

        /// A link or image target that has to be percent-encoded.
        fn check_target(&mut self, url: &str, brackets: (char, char)) {
            if encode_url(url, brackets) != url {
                self.simplified("target percent-encoded, as Creole can't hold it literally");
            }
        }

        /// Runs of inline nodes among the blocks become paragraphs.
        fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
            let mut out = Vec::new();
            let mut rest = nodes;
            while let Some(first) = rest.first() {
                let run = rest
                    .iter()
                    .take_while(|n| is_inline(n.kind.as_str()))
                    .count();
                if run > 0 {
                    out.push(Block::Paragraph {
                        inlines: self.inlines(&rest[..run]),
                        span: NONE,
                    });
                } else {
                    self.block(first, &mut out);
                }
                rest = &rest[run.max(1)..];
            }
            out
        }

        fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
            let block = match node.kind.as_str() {
                node::PARAGRAPH => {
                    self.lost_props(node, &[]);
                    Block::Paragraph {
                        inlines: self.inlines(&node.children),
                        span: NONE,
                    }
                }
                node::HEADING => {
                    self.lost_props(node, &[prop::LEVEL]);
                    let inlines = self.inlines(&node.children);
                    if inlines
                        .iter()
                        .any(|i| !matches!(i, Inline::Text(..) | Inline::SoftBreak(_)))
                    {
                        self.simplified("Creole headings hold plain text only");
                    }
                    Block::Heading {
                        level: node.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u8,
                        inlines,
                        span: NONE,
                    }
                }
                node::CODE_BLOCK => {
                    self.lost_props(node, &[prop::CONTENT]);
                    Block::CodeBlock {
                        content: content(node).to_string(),
                        span: NONE,
                    }
                }
                node::BLOCKQUOTE => {
                    self.lost_props(node, &[MARKER]);
                    let children = self.blocks(&node.children);
                    if children
                        .iter()
                        .any(|b| !matches!(b, Block::Paragraph { .. } | Block::Blockquote { .. }))
                    {
                        self.simplified("Creole indented paragraphs hold no other blocks");
                    }
                    let marker = match node.props.get_str(MARKER) {
                        Some(":") => QuoteMarker::Colon,
                        _ => QuoteMarker::Angle,
                    };
                    Block::Blockquote {
                        marker,
                        children,
                        span: NONE,
                    }
                }
                node::LIST => self.list(node),
                node::TABLE => {
                    self.lost_props(node, &[]);
                    let mut rows = Vec::new();
                    self.rows(node, &mut rows, out);
                    Block::Table { rows, span: NONE }
                }
                node::DEFINITION_LIST => self.definitions(node),
                node::HORIZONTAL_RULE => {
                    self.lost_props(node, &[]);
                    Block::HorizontalRule(NONE)
                }
                node::RAW_BLOCK => {
                    self.lost_props(node, &[prop::CONTENT, prop::FORMAT]);
                    self.unsupported(node, "raw block written as preformatted text");
                    Block::CodeBlock {
                        content: content(node).to_string(),
                        span: NONE,
                    }
                }
                kind => {
                    if !matches!(kind, node::DOCUMENT | node::DIV) {
                        self.unsupported(node, "no Creole equivalent; content kept");
                    }
                    self.lost_props(node, &[prop::CONTENT]);
                    if !content(node).is_empty() {
                        out.push(Block::Paragraph {
                            inlines: vec![Inline::Text(content(node).to_string(), NONE)],
                            span: NONE,
                        });
                    }
                    out.extend(self.blocks(&node.children));
                    return;
                }
            };
            out.push(block);
        }

        fn list(&mut self, node: &Node) -> Block {
            let kept = match node.props.get_int(prop::START) {
                Some(1) => &[prop::ORDERED, prop::START][..],
                _ => &[prop::ORDERED],
            };
            self.lost_props(node, kept);
            let mut items = Vec::new();
            for child in &node.children {
                let blocks = if child.kind.as_str() == node::LIST_ITEM {
                    self.lost_props(child, &[]);
                    self.blocks(&child.children)
                } else {
                    self.blocks(std::slice::from_ref(child))
                };
                let nested = match blocks.split_first() {
                    Some((Block::Paragraph { .. }, rest)) => rest,
                    _ => &blocks,
                };
                let ordered = |b: &Block| match b {
                    Block::List { ordered, .. } => Some(*ordered),
                    _ => None,
                };
                let fits = nested.iter().all(|b| ordered(b).is_some());
                if nested
                    .windows(2)
                    .any(|w| ordered(&w[0]).is_some() && ordered(&w[0]) == ordered(&w[1]))
                {
                    self.simplified("adjacent lists of one kind in a list item become one list");
                }
                if !fits {
                    self.simplified("Creole list items hold one paragraph and nested lists");
                }
                items.push(ListItem { blocks, span: NONE });
            }
            Block::List {
                ordered: node.props.get_bool(prop::ORDERED).unwrap_or(false),
                items,
                span: NONE,
            }
        }

        /// Collect rows through head/body/foot wrappers. Anything else, such
        /// as a caption, goes before the table.
        fn rows(&mut self, node: &Node, rows: &mut Vec<TableRow>, before: &mut Vec<Block>) {
            for child in &node.children {
                match child.kind.as_str() {
                    node::TABLE_ROW => {
                        self.lost_props(child, &[]);
                        let mut cells = Vec::new();
                        for cell in &child.children {
                            let kept: Vec<_> = [prop::COLSPAN, prop::ROWSPAN]
                                .into_iter()
                                .filter(|name| cell.props.get_int(name) == Some(1))
                                .collect();
                            self.lost_props(cell, &kept);
                            cells.push(TableCell {
                                is_header: cell.kind.as_str() == node::TABLE_HEADER,
                                inlines: self.flat_inlines(&cell.children),
                                span: NONE,
                            });
                        }
                        rows.push(TableRow { cells, span: NONE });
                    }
                    node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                        self.lost_props(child, &[]);
                        self.rows(child, rows, before)
                    }
                    _ => self.block(child, before),
                }
            }
        }

        fn definitions(&mut self, node: &Node) -> Block {
            self.lost_props(node, &[]);
            let mut items: Vec<DefinitionItem> = Vec::new();
            for child in &node.children {
                self.lost_props(child, &[SAME_LINE]);
                let inlines = self.flat_inlines(&child.children);
                if child.kind.as_str() == node::DEFINITION_TERM || items.is_empty() {
                    items.push(DefinitionItem {
                        term: DefinitionTerm {
                            inlines: Vec::new(),
                            span: NONE,
                        },
                        descs: Vec::new(),
                        span: NONE,
                    });
                }
                let Some(item) = items.last_mut() else {
                    continue;
                };
                if child.kind.as_str() == node::DEFINITION_TERM {
                    item.term.inlines = inlines;
                } else {
                    item.descs.push(DefinitionDesc {
                        same_line: child.props.get_bool(SAME_LINE).unwrap_or(false),
                        inlines,
                        span: NONE,
                    });
                }
            }
            Block::DefinitionList { items, span: NONE }
        }

        /// Content for table cells and definitions, which hold no blocks:
        /// blocks are separated by line breaks instead.
        fn flat_inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            let mut after_block = false;
            for node in nodes {
                let kind = node.kind.as_str();
                let block = !is_inline(kind);
                if !out.is_empty() && (block || after_block) {
                    self.simplified("blocks in a table cell or definition joined by line breaks");
                    out.push(Inline::LineBreak(NONE));
                }
                after_block = block;
                if !block {
                    self.inline(node, &mut out);
                } else if kind == node::CODE_BLOCK || kind == node::RAW_BLOCK {
                    self.lost_props(node, &[prop::CONTENT]);
                    for (i, line) in content(node).lines().enumerate() {
                        if i > 0 {
                            out.push(Inline::LineBreak(NONE));
                        }
                        out.push(self.code(line));
                    }
                } else {
                    if kind != node::PARAGRAPH {
                        self.unsupported(node, "not possible here; content kept");
                    }
                    self.lost_props(node, &[prop::CONTENT]);
                    if !content(node).is_empty() {
                        out.push(Inline::Text(content(node).to_string(), NONE));
                    }
                    out.extend(self.flat_inlines(&node.children));
                }
            }
            out
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            out
        }

        fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            let kept: &[&str] = match node.kind.as_str() {
                node::LINK => &[prop::URL, LINK_SYNTAX],
                node::IMAGE => &[prop::URL, prop::ALT],
                node::RAW_INLINE => &[prop::CONTENT, prop::FORMAT],
                node::SPAN if node.props.get_bool(MONOSPACE) == Some(true) => &[MONOSPACE],
                _ => &[prop::CONTENT],
            };
            self.lost_props(node, kept);
            let inline = match node.kind.as_str() {
                node::TEXT => Inline::Text(content(node).to_string(), NONE),
                node::STRONG => Inline::Bold(self.inlines(&node.children), NONE),
                node::EMPHASIS => Inline::Italic(self.inlines(&node.children), NONE),
                node::SUPERSCRIPT => Inline::Superscript(self.inlines(&node.children), NONE),
                node::SUBSCRIPT => Inline::Subscript(self.inlines(&node.children), NONE),
                node::UNDERLINE => Inline::Underline(self.inlines(&node.children), NONE),
                node::SPAN if node.props.get_bool(MONOSPACE) == Some(true) => {
                    Inline::Monospace(self.inlines(&node.children), NONE)
                }
                node::CODE => {
                    if content(node).contains('\n') {
                        self.simplified("inline nowiki can't span lines");
                    }
                    self.code(content(node))
                }
                node::LINK => self.link(node),
                node::IMAGE => {
                    let url = node.props.get_str(prop::URL).unwrap_or_default();
                    self.check_target(url, IMAGE);
                    if url.is_empty() {
                        self.unsupported(node, "image without a URL written with an empty target");
                    }
                    let alt = node.props.get_str(prop::ALT);
                    if alt.is_some_and(|alt| alt.contains('\n')) {
                        self.simplified("newline in image text becomes a space");
                    }
                    Inline::Image {
                        url: url.into(),
                        alt: alt.map(String::from),
                        span: NONE,
                    }
                }
                node::LINE_BREAK => Inline::LineBreak(NONE),
                node::SOFT_BREAK => Inline::SoftBreak(NONE),
                node::RAW_INLINE => {
                    let raw = content(node);
                    let creole = node.props.get_str(prop::FORMAT) == Some(RAW_FORMAT);
                    let between = |open, close| {
                        raw.strip_prefix(open)
                            .and_then(|s| s.strip_suffix(close))
                            .filter(|s| creole && fits_verbatim(open, s))
                            .map(String::from)
                    };
                    if let Some(s) = between("<<<", ">>>") {
                        Inline::Placeholder(s, NONE)
                    } else if let Some(s) = between("<<", ">>") {
                        Inline::Plugin(s, NONE)
                    } else {
                        self.unsupported(node, "raw markup written as nowiki");
                        Inline::Code(raw.to_string(), NONE)
                    }
                }
                kind => {
                    if kind != node::SPAN {
                        self.unsupported(node, "no Creole equivalent; content kept");
                    }
                    if !content(node).is_empty() {
                        out.push(Inline::Text(content(node).to_string(), NONE));
                    }
                    out.extend(self.inlines(&node.children));
                    return;
                }
            };
            out.push(inline);
        }

        fn code(&mut self, content: &str) -> Inline {
            if splits_code(content) {
                self.simplified("inline nowiki can't hold `}}}`, so the code is split there");
            }
            Inline::Code(content.to_string(), NONE)
        }

        fn link(&mut self, node: &Node) -> Inline {
            let url = node.props.get_str(prop::URL).unwrap_or_default();
            self.check_target(url, LINK);
            let arrow = node.props.get_str(LINK_SYNTAX) == Some("arrow");
            let mut children = self.inlines(&node.children);
            if !arrow && matches!(&children[..], [Inline::Text(text, _)] if text == url) {
                children.clear();
            }
            if children.iter().any(|c| {
                !matches!(
                    c,
                    Inline::Text(..) | Inline::Image { .. } | Inline::SoftBreak(_)
                )
            }) {
                self.simplified("Creole link descriptions hold plain text and images only");
            }
            if children
                .iter()
                .any(|c| matches!(c, Inline::Image { url, .. } if url.contains("]]")))
            {
                self.simplified("target percent-encoded, as Creole can't hold it literally");
            }
            let free = children.is_empty() && node.props.get_str(LINK_SYNTAX) == Some("free");
            Inline::Link {
                url: url.to_string(),
                children,
                syntax: if arrow {
                    LinkSyntax::Arrow
                } else if free {
                    LinkSyntax::Free
                } else {
                    LinkSyntax::Bracketed
                },
                span: NONE,
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rescribe_std::builder::*;

        fn emit_str(doc: &Document) -> String {
            String::from_utf8(emit(doc).unwrap().value).unwrap()
        }

        #[test]
        fn inline_constructs() {
            let doc = doc(|d| {
                d.para(|p| {
                    p.strong(|s| s.text("b"))
                        .text(" ")
                        .em(|e| e.text("i"))
                        .text(" ")
                        .code("c")
                        .text(" ")
                        .link("http://a.b", |l| l.text("click"))
                })
            });
            assert_eq!(
                emit_str(&doc),
                "**b** //i// {{{c}}} [[http://a.b|click]]\n\n"
            );
        }

        #[test]
        fn text_directly_in_list_items() {
            let doc =
                doc(|d| d.ordered_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
            assert_eq!(emit_str(&doc), "# one\n# two\n\n");
        }

        #[test]
        fn unsupported_inlines_keep_their_content() {
            let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s.to_string());
            let para = Node::new(node::PARAGRAPH).child(
                Node::new(node::STRIKEOUT)
                    .child(text("a "))
                    .child(Node::new(node::STRONG).child(text("b"))),
            );
            let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(para));
            let result = emit(&doc).unwrap();
            assert_eq!(result.value, b"a **b**\n\n");
            assert!(result.has_warnings());
        }

        fn warnings(doc: &Document) -> Vec<String> {
            let kinds = emit(doc).unwrap().warnings;
            kinds.iter().map(|w| format!("{:?}", w.kind)).collect()
        }

        fn in_para(node: Node) -> Document {
            let para = Node::new(node::PARAGRAPH).child(node);
            Document::new().with_content(Node::new(node::DOCUMENT).child(para))
        }

        #[test]
        fn lost_properties_are_reported() {
            for name in [prop::ID, prop::STYLE_ALIGN, prop::CLASSES] {
                for kind in [node::SPAN, node::STRONG, node::TEXT] {
                    let doc = in_para(Node::new(kind).prop(name, "x".to_string()));
                    let expected = format!("UnsupportedProperty({name:?})");
                    assert!(warnings(&doc).contains(&expected), "{name} on {kind}");
                }
                for kind in [node::DIV, node::LIST, node::TABLE, node::PARAGRAPH] {
                    let block = Node::new(kind).prop(name, "x".to_string());
                    let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(block));
                    let expected = format!("UnsupportedProperty({name:?})");
                    assert!(warnings(&doc).contains(&expected), "{name} on {kind}");
                }
            }
        }

        #[test]
        fn lost_document_parts_are_reported() {
            let mut doc =
                in_para(Node::new(node::IMAGE).prop(prop::RESOURCE_ID, "res_0".to_string()));
            doc.metadata.set("title", "T".to_string());
            doc.embed(rescribe_core::Resource::png(vec![1]));
            let warnings = warnings(&doc).join("\n");
            for expected in [
                "UnsupportedProperty(\"resource\")",
                "UnsupportedNode(\"image\")",
                "UnsupportedProperty(\"title\")",
                "ResourceFailed",
            ] {
                assert!(warnings.contains(expected), "{expected} not in {warnings}");
            }
        }

        #[test]
        fn altered_targets_and_image_text_are_reported() {
            let image = |url: &str, alt: &str| {
                in_para(
                    Node::new(node::IMAGE)
                        .prop(prop::URL, url.to_string())
                        .prop(prop::ALT, alt.to_string()),
                )
            };
            assert!(warnings(&image("a.png", "b")).is_empty());
            assert_eq!(warnings(&image("a|b.png", "b")).len(), 1);
            assert_eq!(warnings(&image("a.png", "b\nc")).len(), 1);
            let link = Node::new(node::LINK).prop(prop::URL, "Page|x".to_string());
            assert_eq!(warnings(&in_para(link)).len(), 1);
        }

        #[test]
        fn split_code_is_reported() {
            let code = |s: &str| in_para(Node::new(node::CODE).prop(prop::CONTENT, s.to_string()));
            for content in ["}}}ab", "ab }}} cd", "ab}}}cd"] {
                assert_eq!(warnings(&code(content)).len(), 1, "{content}");
            }
            for content in ["ab}}}", "a}}b", "}}}}"] {
                assert!(warnings(&code(content)).is_empty(), "{content}");
            }
        }

        #[test]
        fn adjacent_nested_lists_are_reported() {
            let list = |text: &str| {
                let text = Node::new(node::TEXT).prop(prop::CONTENT, text.to_string());
                Node::new(node::LIST).child(Node::new(node::LIST_ITEM).child(text))
            };
            let nested = |second: bool| {
                let lists = if second {
                    vec![list("b"), list("c")]
                } else {
                    vec![list("b")]
                };
                let outer = Node::new(node::LIST).child(Node::new(node::LIST_ITEM).children(lists));
                Document::new().with_content(Node::new(node::DOCUMENT).child(outer))
            };
            assert!(warnings(&nested(false)).is_empty());
            assert_eq!(warnings(&nested(true)).len(), 1);
        }

        #[cfg(feature = "reader-ast")]
        #[test]
        fn creole_survives_the_document() {
            for input in [
                "##m//i//## ^^p^^ ,,b,, __u__\n\n",
                "<<toc>> <<<x>>> {{{c}}}\n\n",
                "[[a -> b]] [[b|a]] [[b]] http://a.b\n\n",
                "[[b -> b]]\n\n",
                "; a: b\n: c\n\n: d\n\n",
            ] {
                let doc = crate::rescribe::parse(input).unwrap().value;
                let out = emit(&doc).unwrap();
                assert_eq!(String::from_utf8_lossy(&out.value), input);
                assert!(!out.has_warnings(), "{input:?}: {:?}", out.warnings);
            }
        }
    }
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
