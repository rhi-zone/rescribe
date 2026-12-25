//! From a `Document` to txt2tags markup.

use super::*;
use crate::parse::is_label;
use crate::{
    Block, CellAlign, CommentKind, Inline, Span, T2tDoc, TableCell, TableComment, TableRow,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

const NONE: Span = Span::NONE;

/// Emit a document as txt2tags markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as txt2tags markup with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut cx = Converter::default();
    let field = |key| doc.metadata.get_str(key).map(str::to_string);
    let t2t = T2tDoc {
        title: field(prop::TITLE).filter(|t| !t.trim().is_empty()),
        author: field("author"),
        date: field(prop::DATE),
        blocks: cx.blocks(&doc.content.children),
        ..Default::default()
    };
    if t2t.title.is_none() && (t2t.author.is_some() || t2t.date.is_some()) {
        cx.lost("author or date without a title");
    }
    let known = [prop::TITLE, "author", prop::DATE];
    for (key, _) in doc.metadata.iter() {
        if !known.contains(&key.as_str()) || doc.metadata.get_str(key).is_none() {
            cx.lost(&format!("metadata `{key}`"));
        }
    }
    let (output, losses) = crate::emit::emit_with_losses(&t2t);
    for what in losses {
        cx.lost(what);
    }
    Ok(ConversionResult::with_warnings(
        output.into_bytes(),
        cx.warnings,
    ))
}

fn text_of(node: &Node, out: &mut String) {
    out.push_str(node.props.get_str(prop::CONTENT).unwrap_or(""));
    for child in &node.children {
        text_of(child, out);
    }
}

fn string(node: &Node, key: &str) -> String {
    node.props.get_str(key).unwrap_or("").to_string()
}

fn flag(node: &Node, key: &str) -> bool {
    node.props.get_bool(key).unwrap_or(false)
}

fn comment_kind(name: &str) -> CommentKind {
    match name {
        "area" => CommentKind::Area,
        "setting" => CommentKind::Setting,
        _ => CommentKind::Line,
    }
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
    )
}

#[derive(Default)]
struct Converter {
    warnings: Vec<FidelityWarning>,
}

impl Converter {
    fn lost(&mut self, what: &str) {
        self.warnings.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::FeatureLost(what.to_string()),
            format!("txt2tags can't express {what}"),
        ));
    }

    fn simplified(&mut self, kind: &str) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(kind.to_string()),
            format!("txt2tags has no `{kind}`; only its contents are written"),
        ));
    }

    /// Runs of inline nodes between blocks become paragraphs.
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut i = 0;
        while i < nodes.len() {
            let run = nodes[i..]
                .iter()
                .take_while(|n| is_inline(n.kind.as_str()))
                .count();
            if run > 0 {
                blocks.push(Block::Paragraph {
                    inlines: self.inlines(&nodes[i..i + run]),
                    span: NONE,
                });
                i += run;
            } else {
                self.block(&nodes[i], &mut blocks);
                i += 1;
            }
        }
        blocks
    }

    fn block(&mut self, node: &Node, out: &mut Vec<Block>) {
        let one_line = flag(node, ONE_LINE);
        let block = match node.kind.as_str() {
            node::PARAGRAPH if flag(node, RAW) => {
                let mut content = String::new();
                text_of(node, &mut content);
                Block::RawBlock {
                    content,
                    one_line,
                    span: NONE,
                }
            }
            node::PARAGRAPH => Block::Paragraph {
                inlines: self.inlines(&node.children),
                span: NONE,
            },
            node::HEADING => {
                let level = node.props.get_int(prop::LEVEL).unwrap_or(1);
                if !(1..=5).contains(&level) {
                    self.lost("titles deeper than level 5");
                }
                if node.children.iter().any(|c| c.kind.as_str() != node::TEXT) {
                    self.lost("markup in a title");
                }
                let label = node.props.get_str(prop::ID).map(str::to_string);
                if label.as_deref().is_some_and(|l| !is_label(l)) {
                    self.lost(
                        "title labels with characters other than letters, digits, `_` and `-`",
                    );
                }
                Block::Heading {
                    level: level.clamp(1, 5) as u8,
                    numbered: flag(node, NUMBERED),
                    label,
                    inlines: self.line(&node.children),
                    span: NONE,
                }
            }
            node::CODE_BLOCK => {
                if node.props.get_str(prop::LANGUAGE).is_some() {
                    self.lost("the language of a code block");
                }
                Block::CodeBlock {
                    content: string(node, prop::CONTENT),
                    one_line,
                    span: NONE,
                }
            }
            node::RAW_BLOCK => {
                let content = string(node, prop::CONTENT);
                match node.props.get_str(COMMENT) {
                    Some(kind) => Block::Comment {
                        content,
                        kind: comment_kind(kind),
                        span: NONE,
                    },
                    None => {
                        self.raw_format(node);
                        Block::TaggedBlock {
                            content,
                            one_line,
                            span: NONE,
                        }
                    }
                }
            }
            node::BLOCKQUOTE => {
                let children = self.blocks(&node.children);
                self.check_quote(&children);
                Block::Blockquote {
                    children,
                    span: NONE,
                }
            }
            node::LIST => {
                if node.props.get_int(prop::START).is_some_and(|s| s != 1) {
                    self.lost("the start number of a list");
                }
                Block::List {
                    ordered: flag(node, prop::ORDERED),
                    items: node
                        .children
                        .iter()
                        .map(|item| {
                            let blocks = if item.kind.as_str() == node::LIST_ITEM {
                                self.blocks(&item.children)
                            } else {
                                self.blocks(std::slice::from_ref(item))
                            };
                            self.check_item(&blocks);
                            blocks
                        })
                        .collect(),
                    span: NONE,
                }
            }
            node::DEFINITION_LIST => {
                let mut items: Vec<(Vec<Inline>, Vec<Block>)> = Vec::new();
                for child in &node.children {
                    if child.kind.as_str() == node::DEFINITION_TERM {
                        items.push((self.line(&child.children), Vec::new()));
                        continue;
                    }
                    let mut blocks = if child.kind.as_str() == node::DEFINITION_DESC {
                        self.blocks(&child.children)
                    } else {
                        self.blocks(std::slice::from_ref(child))
                    };
                    self.check_item(&blocks);
                    match items.last_mut() {
                        Some(item) => item.1.append(&mut blocks),
                        None => items.push((Vec::new(), blocks)),
                    }
                }
                Block::DefinitionList { items, span: NONE }
            }
            node::TABLE => {
                let mut rows = Vec::new();
                self.rows(&node.children, &mut rows, out);
                Block::Table {
                    rows,
                    centered: flag(node, CENTERED),
                    span: NONE,
                }
            }
            node::HORIZONTAL_RULE => Block::HorizontalRule {
                marks: string(node, MARKS),
                span: NONE,
            },
            kind => {
                if kind != node::DOCUMENT {
                    self.simplified(kind);
                }
                let content = string(node, prop::CONTENT);
                if !content.is_empty() {
                    out.push(Block::Paragraph {
                        inlines: vec![Inline::Text(content, NONE)],
                        span: NONE,
                    });
                }
                out.append(&mut self.blocks(&node.children));
                return;
            }
        };
        out.push(block);
    }

    /// Rows can be grouped in a head, body and foot. Anything else goes before the table.
    fn rows(&mut self, nodes: &[Node], rows: &mut Vec<TableRow>, before: &mut Vec<Block>) {
        for node in nodes {
            match node.kind.as_str() {
                node::TABLE_ROW => rows.push(self.row(node)),
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    self.rows(&node.children, rows, before);
                }
                _ => self.block(node, before),
            }
        }
    }

    fn row(&mut self, node: &Node) -> TableRow {
        let mut comments = Vec::new();
        if let Some(PropValue::List(list)) = node.props.get(COMMENTS) {
            for pair in list.chunks_exact(2) {
                if let [PropValue::String(kind), PropValue::String(content)] = pair {
                    comments.push(TableComment {
                        content: content.clone(),
                        kind: comment_kind(kind),
                        span: NONE,
                    });
                }
            }
        }
        TableRow {
            is_header: node
                .children
                .first()
                .is_some_and(|c| c.kind.as_str() == node::TABLE_HEADER),
            border: flag(node, BORDER),
            comments,
            span: NONE,
            cells: node.children.iter().map(|c| self.cell(c)).collect(),
        }
    }

    fn cell(&mut self, node: &Node) -> TableCell {
        if node.props.get_int(prop::ROWSPAN).is_some_and(|n| n > 1) {
            self.lost("cells that cover several rows");
        }
        let mut inlines = Vec::new();
        for child in &node.children {
            if child.kind.as_str() == node::PARAGRAPH {
                if !inlines.is_empty() {
                    inlines.push(Inline::SoftBreak(NONE));
                }
                inlines.append(&mut self.inlines(&child.children));
            } else {
                self.inline(child, &mut inlines);
            }
        }
        self.check_line(&inlines);
        TableCell {
            inlines,
            align: match node.props.get_str(prop::STYLE_ALIGN) {
                Some("center") => CellAlign::Center,
                Some("right") => CellAlign::Right,
                _ => CellAlign::Left,
            },
            colspan: node.props.get_int(prop::COLSPAN).unwrap_or(1).max(1) as usize,
            span: NONE,
        }
    }

    fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        out
    }

    fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
        let inline = match node.kind.as_str() {
            node::TEXT if flag(node, RAW) && flag(node, AREA) => Inline::RawArea {
                content: string(node, prop::CONTENT),
                one_line: flag(node, ONE_LINE),
                span: NONE,
            },
            node::TEXT if flag(node, RAW) => Inline::Verbatim(string(node, prop::CONTENT), NONE),
            node::TEXT => Inline::Text(string(node, prop::CONTENT), NONE),
            node::STRONG => Inline::Bold(self.inlines(&node.children), NONE),
            node::EMPHASIS => Inline::Italic(self.inlines(&node.children), NONE),
            node::UNDERLINE => Inline::Underline(self.inlines(&node.children), NONE),
            node::STRIKEOUT => Inline::Strikethrough(self.inlines(&node.children), NONE),
            node::CODE => Inline::Code(string(node, prop::CONTENT), NONE),
            node::LINK => {
                if node.props.get_str(prop::TITLE).is_some() {
                    self.lost("the title of a link");
                }
                let source = node.props.get_str(SOURCE_URL);
                let url = source.or(node.props.get_str(prop::URL)).unwrap_or("");
                let children = self.line(&node.children);
                self.check_label(&children);
                // A plain address is its own label.
                let is_own_label = matches!(&children[..], [Inline::Text(s, _)] if s == url);
                Inline::Link {
                    url: url.to_string(),
                    children,
                    bare: flag(node, BARE) && is_own_label,
                    span: NONE,
                }
            }
            node::IMAGE => {
                if node.props.get_str(prop::ALT).is_some_and(|s| !s.is_empty()) {
                    self.lost("the description of an image");
                }
                Inline::Image {
                    url: string(node, prop::URL),
                    span: NONE,
                }
            }
            node::LINE_BREAK => {
                self.lost("a line break");
                Inline::LineBreak(NONE)
            }
            node::SOFT_BREAK => Inline::SoftBreak(NONE),
            node::RAW_INLINE => {
                let content = string(node, prop::CONTENT);
                if flag(node, MACRO) {
                    Inline::Macro(content, NONE)
                } else if let Some(kind) = node.props.get_str(COMMENT) {
                    Inline::Comment {
                        content,
                        kind: comment_kind(kind),
                        span: NONE,
                    }
                } else {
                    self.raw_format(node);
                    if flag(node, AREA) {
                        Inline::TaggedArea {
                            content,
                            one_line: flag(node, ONE_LINE),
                            span: NONE,
                        }
                    } else {
                        Inline::Tagged(content, NONE)
                    }
                }
            }
            kind => {
                if kind != node::SPAN || node.props.iter().next().is_some() {
                    self.simplified(kind);
                }
                let content = string(node, prop::CONTENT);
                if !content.is_empty() {
                    out.push(Inline::Text(content, NONE));
                }
                out.append(&mut self.inlines(&node.children));
                return;
            }
        };
        out.push(inline);
    }

    /// Convert the contents of something that must stay on one line.
    fn line(&mut self, nodes: &[Node]) -> Vec<Inline> {
        let inlines = self.inlines(nodes);
        self.check_line(&inlines);
        inlines
    }

    fn check_line(&mut self, inlines: &[Inline]) {
        if inlines.iter().any(|i| matches!(i, Inline::Comment { .. })) {
            self.lost("comments inside a title, term, table cell or link");
        }
    }

    fn check_label(&mut self, label: &[Inline]) {
        let has_markup = label.iter().any(|i| match i {
            Inline::Bold(..)
            | Inline::Italic(..)
            | Inline::Underline(..)
            | Inline::Strikethrough(..) => true,
            Inline::Image { .. } => label.len() > 1,
            _ => false,
        });
        if has_markup {
            self.lost("markup in the text of a link");
        }
    }

    fn check_quote(&mut self, blocks: &[Block]) {
        let mut previous = None;
        for block in blocks {
            let is_paragraph = |b: Option<&Block>| matches!(b, Some(Block::Paragraph { .. }));
            match block {
                Block::Paragraph { .. } | Block::Comment { .. } if is_paragraph(previous) => {
                    self.lost("several paragraphs in a quote");
                }
                Block::RawBlock { .. } | Block::TaggedBlock { .. }
                    if previous.is_none() || is_paragraph(previous) =>
                {
                    self.lost("a raw block in a quote, apart from its paragraphs");
                }
                _ => {}
            }
            if let Some(name) = match block {
                Block::Heading { .. } => Some("a title"),
                Block::List { .. } | Block::DefinitionList { .. } => Some("a list"),
                Block::Table { .. } => Some("a table"),
                Block::CodeBlock { .. } => Some("a code block"),
                _ => None,
            } {
                self.lost(&format!("{name} in a quote"));
            }
            previous = Some(block);
        }
    }

    fn check_item(&mut self, blocks: &[Block]) {
        for block in blocks {
            if let Some(name) = match block {
                Block::Heading { .. } => Some("a title"),
                Block::Table { .. } => Some("a table"),
                Block::Blockquote { .. } => Some("a quote"),
                Block::HorizontalRule { .. } => Some("a line"),
                _ => None,
            } {
                self.lost(&format!("{name} in a list item"));
            }
        }
    }

    /// Tagged text has no format of its own: it is whatever the document is converted to.
    fn raw_format(&mut self, node: &Node) {
        if let Some(format) = node.props.get_str(prop::FORMAT) {
            self.lost(&format!("that raw content is `{format}`"));
        }
    }
}
