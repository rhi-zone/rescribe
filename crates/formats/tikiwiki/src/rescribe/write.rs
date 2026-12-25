//! `Document` to AST.

use std::collections::{BTreeSet, HashMap};

use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, Severity,
    WarningKind,
};
use rescribe_format_api::Emit as _;
use rescribe_std::{node, prop};

use super::{RAW_FORMAT, key};
use crate::ast::*;
use crate::scan::is_balanced;
use crate::syntax::parse_params;

const NO_SPAN: Span = Span::NONE;

/// Emit a document to TikiWiki markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document to TikiWiki markup with options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut writer = DocumentWriter::default();
    writer.collect_footnotes(&doc.content);
    let mut blocks = writer.blocks(&doc.content.children);
    let mut unused: Vec<_> = writer.footnotes.drain().collect();
    unused.sort_by_key(|(label, _)| *label);
    for (_, definition) in unused {
        writer.lost(node::FOOTNOTE_DEF, "written as text: nothing refers to it");
        blocks.extend(writer.blocks(&definition.children));
    }
    for (key, _) in doc.metadata.iter() {
        writer.unsupported.insert(key.clone());
    }
    let mut warnings = writer.warnings;
    warnings.extend(writer.unsupported.into_iter().map(|key| {
        let message = format!("TikiWiki has no equivalent for the property {key}");
        FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedProperty(key),
            message,
        )
    }));
    let output = source(blocks).into_bytes();
    Ok(ConversionResult::with_warnings(output, warnings))
}

fn source(blocks: Vec<Block>) -> String {
    let doc = TikiwikiDoc {
        blocks,
        span: NO_SPAN,
    };
    String::from_utf8(doc.emit()).unwrap_or_default()
}

/// Properties this module makes use of on some node. `tikiwiki:` ones are not
/// listed.
const KNOWN: [&str; 15] = [
    prop::LEVEL,
    prop::ORDERED,
    prop::LANGUAGE,
    prop::URL,
    prop::ALT,
    prop::CONTENT,
    prop::FORMAT,
    prop::LABEL,
    prop::COLSPAN,
    prop::QUOTE_TYPE,
    prop::STYLE_ALIGN,
    prop::STYLE_COLOR,
    prop::STYLE_BG_COLOR,
    prop::LAYOUT_PAGE_BREAK,
    prop::TITLE,
];

fn is_inline(n: &Node) -> bool {
    matches!(
        n.kind.as_str(),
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

fn string(n: &Node, key: &str) -> String {
    n.props.get_str(key).unwrap_or_default().to_string()
}

fn optional(n: &Node, key: &str) -> Option<String> {
    n.props.get_str(key).map(str::to_string)
}

fn params(n: &Node) -> Params {
    n.props
        .get_str(key::PARAMS)
        .map(parse_params)
        .unwrap_or_default()
}

fn fold(n: &Node) -> Option<Fold> {
    match n.props.get_str(key::FOLD)? {
        "open" => Some(Fold::Open),
        "closed" => Some(Fold::Closed),
        _ => None,
    }
}

fn text(s: impl Into<String>) -> Inline {
    Inline::Text(s.into(), NO_SPAN)
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph {
        inlines,
        span: NO_SPAN,
    }
}

fn plugin(name: &str, args: String, body: String) -> Inline {
    Inline::Plugin {
        name: name.to_string(),
        args,
        body: Some(body),
        span: NO_SPAN,
    }
}

#[derive(Default)]
struct DocumentWriter<'a> {
    warnings: Vec<FidelityWarning>,
    /// Properties that were left out, each reported once.
    unsupported: BTreeSet<String>,
    /// Definitions not written yet. Taking one out when it is referred to
    /// also ends definitions that refer to themselves.
    footnotes: HashMap<&'a str, &'a Node>,
}

impl<'a> DocumentWriter<'a> {
    fn collect_footnotes(&mut self, n: &'a Node) {
        for child in &n.children {
            if child.kind.as_str() == node::FOOTNOTE_DEF {
                let label = child.props.get_str(prop::LABEL).unwrap_or_default();
                self.footnotes.insert(label, child);
            }
            self.collect_footnotes(child);
        }
    }

    fn lost(&mut self, kind: &str, what: &str) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(kind.to_string()),
            format!("{kind}: {what}"),
        ));
    }

    fn check_props(&mut self, n: &Node) {
        for (key, _) in n.props.iter() {
            if !key.starts_with("tikiwiki:") && !KNOWN.contains(&key.as_str()) {
                self.unsupported.insert(key.clone());
            }
        }
    }

    // ── Blocks ──────────────────────────────────────────────────────────

    /// Inlines among the nodes are gathered into paragraphs.
    fn blocks(&mut self, nodes: &'a [Node]) -> Vec<Block> {
        let mut blocks = Vec::new();
        for run in nodes.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
            if is_inline(&run[0]) {
                blocks.push(paragraph(self.inlines(run)));
            } else {
                self.block(&run[0], &mut blocks);
            }
        }
        blocks
    }

    fn block(&mut self, n: &'a Node, out: &mut Vec<Block>) {
        self.check_props(n);
        let span = NO_SPAN;
        let block = match n.kind.as_str() {
            node::PARAGRAPH => paragraph(self.inlines(&n.children)),
            node::HEADING => {
                let level = n.props.get_int(prop::LEVEL).unwrap_or(1);
                if !(1..=6).contains(&level) {
                    self.lost(node::HEADING, "levels go from 1 to 6");
                }
                Block::Heading {
                    level: level.clamp(1, 6) as u8,
                    fold: fold(n),
                    numbering: match n.props.get_str(key::NUMBERING) {
                        Some("numbered") => HeadingNumbering::Numbered,
                        Some("restart") => HeadingNumbering::Restart,
                        _ => HeadingNumbering::None,
                    },
                    inlines: self.inlines(&n.children),
                    span,
                }
            }
            node::CODE_BLOCK => {
                let content = string(n, prop::CONTENT);
                match n.props.get_str(key::PREFORMATTED) {
                    Some(kind) => Block::Preformatted {
                        wiki: kind == "pre",
                        content,
                        span,
                    },
                    None => {
                        let mut params = params(n);
                        let language = n.props.get_str(prop::LANGUAGE);
                        if let Some(language) = language
                            && code_language(&params) != Some(language)
                        {
                            params.push(("colors".into(), language.into()));
                        }
                        if !params.is_empty() && !is_balanced("CODE", &content) {
                            self.lost(
                                node::CODE_BLOCK,
                                "written as ~pp~, without its language and other parameters: \
                                 a plugin tag in it would end {CODE} elsewhere",
                            );
                        }
                        Block::CodeBlock {
                            params,
                            content,
                            span,
                        }
                    }
                }
            }
            node::BLOCKQUOTE => Block::Blockquote {
                params: params(n),
                blocks: self.blocks(&n.children),
                span,
            },
            node::LIST => Block::List {
                ordered: n.props.get_bool(prop::ORDERED).unwrap_or(false),
                items: n.children.iter().map(|item| self.item(item)).collect(),
                span,
            },
            node::DEFINITION_LIST => Block::DefinitionList {
                items: self.definitions(&n.children),
                span,
            },
            node::TABLE => {
                let mut rows = Vec::new();
                self.rows(&n.children, &mut rows, out);
                Block::Table { rows, span }
            }
            node::HORIZONTAL_RULE => Block::HorizontalRule {
                width: n.props.get_int(key::WIDTH).unwrap_or(3).clamp(3, 1000) as usize,
                span,
            },
            node::RAW_BLOCK => {
                let content = string(n, prop::CONTENT);
                match n.props.get_str(prop::FORMAT) {
                    Some(RAW_FORMAT) => return out.extend(crate::parse(&content).0.blocks),
                    Some("html") => paragraph(vec![self.html(content)]),
                    _ => return self.lost(node::RAW_BLOCK, "left out: it is for another format"),
                }
            }
            // Written where it is referred to.
            node::FOOTNOTE_DEF => return,
            node::DIV => return self.div(n, out),
            kind => {
                self.lost(kind, "only its content was written");
                if let Some(content) = n.props.get_str(prop::CONTENT) {
                    out.push(paragraph(vec![text(content)]));
                }
                return out.extend(self.blocks(&n.children));
            }
        };
        out.push(block);
    }

    fn div(&mut self, n: &'a Node, out: &mut Vec<Block>) {
        if n.props.get_bool(prop::LAYOUT_PAGE_BREAK) == Some(true) {
            out.push(Block::PageBreak { span: NO_SPAN });
        }
        let blocks = self.blocks(&n.children);
        if n.props.contains(key::TITLE_BAR)
            && let [Block::Paragraph { inlines, .. }] = &blocks[..]
        {
            let inlines = inlines.clone();
            return out.push(Block::TitleBar {
                inlines,
                span: NO_SPAN,
            });
        }
        let kind = n.props.get_str(key::CONTAINER);
        let centered = n.props.get_str(prop::STYLE_ALIGN) == Some("center");
        match kind.and_then(ContainerKind::from_plugin_name) {
            Some(kind) => out.push(container(kind, params(n), blocks)),
            None if centered => out.push(container(ContainerKind::Center, params(n), blocks)),
            None => out.extend(blocks),
        }
    }

    /// Items are lines: they hold inlines, further paragraphs and lists.
    fn item(&mut self, n: &'a Node) -> ListItem {
        self.check_props(n);
        let mut item = ListItem {
            implicit: n.props.contains(key::IMPLICIT),
            fold: fold(n),
            ..ListItem::default()
        };
        for (i, block) in self.blocks(&n.children).into_iter().enumerate() {
            match block {
                Block::Paragraph { inlines, .. } if i == 0 => item.inlines = inlines,
                Block::Paragraph { .. } | Block::List { .. } => item.children.push(block),
                other => item.children.push(self.one_line(other)),
            }
        }
        item.implicit &=
            item.inlines.is_empty() && matches!(item.children.first(), Some(Block::List { .. }));
        let joined = item.children.windows(2).any(|pair| {
            matches!(pair, [Block::List { ordered: a, .. }, Block::List { ordered: b, .. }]
                if a == b)
        });
        if joined {
            self.lost(node::LIST, "joined to the list before it in the same item");
        }
        item
    }

    /// Put a block where only inlines can be. A plugin can, whatever its body.
    fn one_line(&mut self, block: Block) -> Block {
        let source = source(vec![block]);
        if is_balanced("DIV", &source) {
            let body = format!("\n{source}");
            return paragraph(vec![plugin("DIV", String::new(), body)]);
        }
        self.lost(node::LIST_ITEM, "a block in it was written as plain text");
        paragraph(vec![Inline::Preformatted {
            wiki: true,
            content: source,
            span: NO_SPAN,
        }])
    }

    /// The HTML plugin, if it can contain `content`.
    fn html(&mut self, content: String) -> Inline {
        if is_balanced("HTML", &content) {
            return plugin("HTML", String::new(), content);
        }
        self.lost(
            node::RAW_INLINE,
            "HTML with a plugin tag in it was written as preformatted text",
        );
        Inline::Preformatted {
            wiki: false,
            content,
            span: NO_SPAN,
        }
    }

    fn definitions(&mut self, nodes: &'a [Node]) -> Vec<DefinitionItem> {
        let mut items: Vec<DefinitionItem> = Vec::new();
        for n in nodes {
            self.check_props(n);
            if n.kind.as_str() == node::DEFINITION_TERM {
                items.push(DefinitionItem {
                    term: self.inlines(&n.children),
                    ..DefinitionItem::default()
                });
                continue;
            }
            let desc = self.inlines(&n.children);
            match items.last_mut().filter(|item| item.desc.is_empty()) {
                Some(item) => item.desc = desc,
                None => items.push(DefinitionItem {
                    desc,
                    ..DefinitionItem::default()
                }),
            }
        }
        items
    }

    /// Captions and the like go before the table.
    fn rows(&mut self, nodes: &'a [Node], rows: &mut Vec<TableRow>, before: &mut Vec<Block>) {
        for n in nodes {
            match n.kind.as_str() {
                node::TABLE_ROW => {
                    let row = self.row(n, rows.is_empty());
                    rows.push(row);
                }
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    if n.kind.as_str() != node::TABLE_BODY {
                        self.lost(n.kind.as_str(), "written as ordinary rows");
                    }
                    self.rows(&n.children, rows, before);
                }
                _ => {
                    self.lost(n.kind.as_str(), "written before its table");
                    before.extend(self.blocks(&n.children));
                }
            }
        }
    }

    fn row(&mut self, n: &'a Node, first: bool) -> TableRow {
        self.check_props(n);
        let mut cells = Vec::new();
        for (i, cell) in n.children.iter().enumerate() {
            self.check_props(cell);
            if cell.kind.as_str() == node::TABLE_HEADER {
                self.lost(node::TABLE_HEADER, "written as an ordinary cell");
            }
            cells.push(TableCell {
                inlines: self.inlines(&cell.children),
                span: NO_SPAN,
            });
            let colspan = cell.props.get_int(prop::COLSPAN).unwrap_or(1);
            if colspan > 1 && i + 1 < n.children.len() {
                self.lost(node::TABLE_CELL, "only the last cell can span columns");
                cells.extend((1..colspan.min(1000)).map(|_| TableCell::default()));
            }
        }
        let pipes = first || n.props.contains(key::ROW_DELIMITER);
        TableRow {
            delimiter: if pipes {
                RowDelimiter::Pipes
            } else {
                RowDelimiter::Newline
            },
            cells,
            span: NO_SPAN,
        }
    }

    // ── Inlines ─────────────────────────────────────────────────────────

    /// Blocks among the nodes are written as their content, separated by line
    /// breaks.
    fn inlines(&mut self, nodes: &'a [Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        let mut after_block = false;
        for n in nodes {
            let block = !is_inline(n);
            if (block || after_block) && !out.is_empty() {
                out.push(Inline::LineBreak { span: NO_SPAN });
                self.lost(n.kind.as_str(), "joined to the block before it");
            }
            after_block = block;
            self.inline(n, &mut out);
        }
        out
    }

    fn inline(&mut self, n: &'a Node, out: &mut Vec<Inline>) {
        self.check_props(n);
        let span = NO_SPAN;
        let content = || string(n, prop::CONTENT);
        let inline = match n.kind.as_str() {
            node::TEXT => {
                if let Some(source) = n.props.get_str(key::CHAR_REF)
                    && let Some(ch) = content().chars().next()
                {
                    let source = source.to_string();
                    Inline::CharRef { source, ch, span }
                } else if n.props.contains(key::NOWIKI) {
                    Inline::Nowiki(content(), span)
                } else {
                    text(content())
                }
            }
            node::STRONG => Inline::Bold(self.inlines(&n.children), span),
            node::EMPHASIS => Inline::Italic(self.inlines(&n.children), span),
            node::UNDERLINE => Inline::Underline(self.inlines(&n.children), span),
            node::STRIKEOUT => Inline::Strikethrough(self.inlines(&n.children), span),
            node::SUPERSCRIPT => Inline::Superscript(self.inlines(&n.children), span),
            node::SUBSCRIPT => Inline::Subscript(self.inlines(&n.children), span),
            node::LINE_BREAK => Inline::LineBreak { span },
            node::SOFT_BREAK => Inline::SoftBreak { span },
            node::CODE | node::CODE_BLOCK => match n.props.get_str(key::PREFORMATTED) {
                Some(kind) => Inline::Preformatted {
                    wiki: kind == "pre",
                    content: content(),
                    span,
                },
                None => Inline::Code(content(), span),
            },
            node::LINK => self.link(n),
            node::IMAGE => {
                let mut params = params(n);
                if let Some(title) = optional(n, prop::TITLE) {
                    params.push(("title".into(), title));
                }
                Inline::Image {
                    url: string(n, prop::URL),
                    alt: string(n, prop::ALT),
                    params,
                    span,
                }
            }
            node::SPAN => {
                let children = self.inlines(&n.children);
                return self.styled(n, children, out);
            }
            node::RAW_INLINE => match n.props.get_str(prop::FORMAT) {
                Some(RAW_FORMAT) => {
                    for block in crate::parse(&content()).0.blocks {
                        match block {
                            Block::Paragraph { inlines, .. } => out.extend(inlines),
                            _ => self.lost(node::RAW_INLINE, "left out: it is not inline"),
                        }
                    }
                    return;
                }
                Some("html") => self.html(content()),
                _ => return self.lost(node::RAW_INLINE, "left out: it is for another format"),
            },
            node::FOOTNOTE_REF => {
                let label = n.props.get_str(prop::LABEL).unwrap_or_default();
                let Some(definition) = self.footnotes.remove(label) else {
                    self.lost(node::FOOTNOTE_REF, "no definition is left for it");
                    return out.push(text(format!("[{label}]")));
                };
                let body = source(self.blocks(&definition.children));
                plugin("FOOTNOTE", String::new(), body.trim_end().to_string())
            }
            node::FOOTNOTE_DEF => return,
            node::QUOTED => {
                let single = n.props.get_str(prop::QUOTE_TYPE) == Some("single");
                let (open, close) = if single {
                    ("‘", "’")
                } else {
                    ("“", "”")
                };
                out.push(text(open));
                out.extend(self.inlines(&n.children));
                text(close)
            }
            node::PARAGRAPH => return out.extend(self.inlines(&n.children)),
            kind => {
                self.lost(kind, "only its content was written");
                if n.props.contains(prop::CONTENT) {
                    out.push(text(content()));
                }
                return out.extend(self.inlines(&n.children));
            }
        };
        out.push(inline);
    }

    fn link(&mut self, n: &'a Node) -> Inline {
        if n.props.contains(prop::TITLE) {
            self.lost(node::LINK, "links have no title");
        }
        let children = if n.props.contains(key::UNLABELED) {
            Vec::new()
        } else {
            self.inlines(&n.children)
        };
        let relation = optional(n, key::RELATION);
        match optional(n, key::WIKILINK) {
            Some(page) => Inline::WikiLink {
                page,
                anchor: optional(n, key::ANCHOR),
                relation,
                children,
                span: NO_SPAN,
            },
            None => Inline::Link {
                url: string(n, prop::URL),
                children,
                relation,
                span: NO_SPAN,
            },
        }
    }

    fn styled(&mut self, n: &Node, mut children: Vec<Inline>, out: &mut Vec<Inline>) {
        let span = NO_SPAN;
        let foreground = optional(n, prop::STYLE_COLOR);
        let background = optional(n, prop::STYLE_BG_COLOR);
        if foreground.is_some() || background.is_some() {
            children = vec![Inline::Color {
                foreground: foreground.unwrap_or_default(),
                background,
                children,
                span,
            }];
        }
        match n.props.get_str(prop::STYLE_ALIGN) {
            Some("center") => children = vec![Inline::Center(children, span)],
            Some(_) => self.lost(node::SPAN, "text can only be centered"),
            None => {}
        }
        if n.props.contains(key::BOX) {
            children = vec![Inline::Box(children, span)];
        }
        out.append(&mut children);
    }
}

fn container(kind: ContainerKind, params: Params, blocks: Vec<Block>) -> Block {
    Block::Container {
        kind,
        params,
        blocks,
        span: NO_SPAN,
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
    fn inline_markup() {
        let doc = doc(|d| {
            d.para(|p| {
                p.strong(|s| s.text("bold"))
                    .text(" ")
                    .link("http://example.com", |l| l.text("Example"))
            })
        });
        assert_eq!(emit_str(&doc), "__bold__ [http://example.com|Example]\n");
    }

    #[test]
    fn lists() {
        let doc = doc(|d| d.bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
        assert_eq!(emit_str(&doc), "* one\n* two\n");
    }

    #[test]
    fn markup_survives_the_document_model() {
        let input = "!+# Title\n\n* a\n+more\n**- b\n\n||a|b\nc||\n\n;t:d\n\n\
                     ((Page|#x|see)) ~~red:^x^~~ {SUP()}2{SUP} ~hs~ ~np~__~/np~\n";
        let doc = crate::rescribe::parse(input).unwrap().value;
        assert_eq!(emit_str(&doc), input);
    }

    #[test]
    fn link_labels_can_end_in_any_character() {
        for label in [
            "ab|", "||", "]", "ab]", "]]", "[b]", "[a|b]", "[[a|b]]", "a[", "a)",
        ] {
            for key in [None, Some(key::WIKILINK)] {
                let mut link = Node::new(node::LINK)
                    .prop(prop::URL, "x")
                    .child(Node::new(node::TEXT).prop(prop::CONTENT, label));
                if let Some(key) = key {
                    link = link.prop(key, "x");
                }
                let paragraph = Node::new(node::PARAGRAPH).child(link);
                let doc = Document {
                    content: Node::new(node::DOCUMENT).child(paragraph),
                    ..Document::new()
                };
                let markup = emit_str(&doc);
                let read = crate::rescribe::parse(&markup).unwrap().value;
                let inlines = &read.content.children[0].children;
                assert_eq!(inlines.len(), 1, "{markup:?}");
                let text = &inlines[0].children[0];
                assert_eq!(text.props.get_str(prop::CONTENT), Some(label), "{markup:?}");
            }
        }
    }

    #[test]
    fn code_that_cannot_be_in_a_code_plugin_is_reported() {
        let code = |content: &str| {
            let node = Node::new(node::CODE_BLOCK)
                .prop(prop::CONTENT, content)
                .prop(prop::LANGUAGE, "php");
            Document {
                content: Node::new(node::DOCUMENT).child(node),
                ..Document::new()
            }
        };
        for content in ["a {CODE} b", "{QUOTE()}", "~np~", "{img src=\"a"] {
            let result = emit(&code(content)).unwrap();
            assert!(result.has_warnings(), "{content:?}");
            let read = crate::rescribe::parse(&String::from_utf8(result.value).unwrap());
            let block = &read.unwrap().value.content.children[0];
            assert_eq!(block.props.get_str(prop::CONTENT), Some(content));
        }
        let balanced = code("{CODE()}a{CODE} {x}");
        assert!(!emit(&balanced).unwrap().has_warnings());
    }

    #[test]
    fn what_is_left_out_is_reported() {
        let doc = Document {
            content: Node::new(node::DOCUMENT)
                .child(Node::new(node::RAW_BLOCK).prop(prop::FORMAT, "latex")),
            ..Document::new()
        };
        assert!(emit(&doc).unwrap().has_warnings());
    }
}
