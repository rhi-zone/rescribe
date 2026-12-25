//! Translation of `commonmark-fmt`'s AST to a rescribe [`Document`], for the
//! readers of dialects without front matter.

use std::collections::HashMap;

use commonmark_fmt::{
    Block, CmDoc, CodeBlockStyle, ColumnAlignment, EmphasisMarker, HardBreakStyle, HeadingStyle,
    Inline, LinkKind, ListItem, ListKind, OrderedMarker, StrikethroughMarker, TableRow,
    ThematicBreakMarker, plain_text,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, PropValue, Severity, Span, WarningKind,
};
use rescribe_format_api::Parse as _;
use rescribe_std::{Node, node, prop};

/// The extensions of a dialect.
#[derive(Clone, Copy, Debug)]
pub struct Extensions {
    pub tables: bool,
    pub task_lists: bool,
    pub strikethrough: bool,
    pub front_matter: bool,
    pub footnotes: bool,
    pub definition_lists: bool,
    pub math: bool,
}

/// Read Markdown with the given extensions.
pub fn parse(input: &str, _extensions: Extensions) -> ConversionResult<Document> {
    // TODO: pass the extensions on once commonmark-fmt can choose them at run time.
    // Until then every extension is read, whatever the dialect.
    let (doc, diagnostics) = CmDoc::parse(input.as_bytes());
    let warnings = diagnostics
        .into_iter()
        .map(|d| {
            FidelityWarning::new(
                Severity::Minor,
                WarningKind::FeatureLost(d.code.to_string()),
                d.message,
            )
        })
        .collect();
    let root = Node::new(node::DOCUMENT).children(convert_blocks(&doc.blocks));
    let root = link_definitions(&doc, root);
    ConversionResult::with_warnings(Document::new().with_content(root), warnings)
}

/// Link definitions have no node of their own. They are kept as a property of the
/// root so that a Markdown writer can restore them.
fn link_definitions(doc: &CmDoc, root: Node) -> Node {
    if doc.link_defs.is_empty() {
        return root;
    }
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
    root.prop("md:link_definitions", PropValue::List(defs.collect()))
}

fn convert_blocks(blocks: &[Block]) -> Vec<Node> {
    blocks.iter().map(convert_block).collect()
}

fn convert_block(block: &Block) -> Node {
    match block {
        Block::Paragraph { inlines, span } => span_node(
            Node::new(node::PARAGRAPH).children(convert_inlines(inlines)),
            span,
        ),
        Block::Heading {
            level,
            style,
            inlines,
            span,
        } => span_node(
            Node::new(node::HEADING)
                .prop(prop::LEVEL, i64::from(*level))
                .prop(
                    prop::MD_HEADING_STYLE,
                    match style {
                        HeadingStyle::Atx => "atx",
                        HeadingStyle::Setext => "setext",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Block::CodeBlock {
            language,
            content,
            style,
            span,
        } => {
            let mut n = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, content.clone());
            if let Some(lang) = language {
                n = n.prop(prop::LANGUAGE, lang.clone());
            }
            n = match style {
                CodeBlockStyle::Backticks => n.prop(prop::MD_FENCE_CHAR, "`"),
                CodeBlockStyle::Tildes => n.prop(prop::MD_FENCE_CHAR, "~"),
                CodeBlockStyle::Indented => n.prop("md:code_block_style", "indented"),
            };
            span_node(n, span)
        }
        Block::HtmlBlock { content, span } => span_node(
            Node::new(node::RAW_BLOCK)
                .prop(prop::FORMAT, "html")
                .prop(prop::CONTENT, content.clone()),
            span,
        ),
        Block::Blockquote { blocks, span } => span_node(
            Node::new(node::BLOCKQUOTE).children(convert_blocks(blocks)),
            span,
        ),
        Block::List {
            kind,
            items,
            tight,
            span,
        } => {
            let list = Node::new(node::LIST)
                .prop(prop::TIGHT, *tight)
                .children(items.iter().map(|item| convert_list_item(item, *tight)));
            let list = match kind {
                ListKind::Unordered { marker } => list
                    .prop(prop::ORDERED, false)
                    .prop(prop::MD_LIST_MARKER, marker.to_string()),
                ListKind::Ordered { start, marker } => list
                    .prop(prop::ORDERED, true)
                    // List numbers have at most nine digits.
                    .prop(prop::START, *start as i64)
                    .prop(
                        prop::MD_LIST_MARKER,
                        match marker {
                            OrderedMarker::Period => ".",
                            OrderedMarker::Paren => ")",
                        },
                    ),
            };
            span_node(list, span)
        }
        Block::ThematicBreak { marker, span } => span_node(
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
        Block::Table {
            alignments,
            head,
            rows,
            span,
        } => {
            let alignments: Vec<&str> = alignments
                .iter()
                .map(|a| match a {
                    ColumnAlignment::None => "none",
                    ColumnAlignment::Left => "left",
                    ColumnAlignment::Center => "center",
                    ColumnAlignment::Right => "right",
                })
                .collect();
            span_node(
                Node::new(node::TABLE)
                    .prop("column_alignments", alignments.join(","))
                    .child(convert_row(head, node::TABLE_HEADER))
                    .children(rows.iter().map(|row| convert_row(row, node::TABLE_CELL))),
                span,
            )
        }
        Block::FootnoteDefinition {
            label,
            blocks,
            span,
        } => span_node(
            Node::new(node::FOOTNOTE_DEF)
                .prop(prop::LABEL, label.clone())
                .children(convert_blocks(blocks)),
            span,
        ),
        Block::DefinitionList { items, tight, span } => {
            let mut children = Vec::new();
            for item in items {
                children
                    .push(Node::new(node::DEFINITION_TERM).children(convert_inlines(&item.term)));
                children.extend(
                    item.definitions
                        .iter()
                        .map(|d| Node::new(node::DEFINITION_DESC).children(convert_blocks(d))),
                );
            }
            span_node(
                Node::new(node::DEFINITION_LIST)
                    .prop(prop::TIGHT, *tight)
                    .children(children),
                span,
            )
        }
    }
}

fn convert_row(row: &TableRow, cell_kind: &str) -> Node {
    let cells = row.cells.iter().map(|cell| {
        span_node(
            Node::new(cell_kind).children(convert_inlines(&cell.inlines)),
            &cell.span,
        )
    });
    span_node(Node::new(node::TABLE_ROW).children(cells), &row.span)
}

/// The IR has no paragraph in a tight item that holds nothing else.
fn convert_list_item(item: &ListItem, tight: bool) -> Node {
    let children = match item.blocks.as_slice() {
        [Block::Paragraph { inlines, .. }] if tight => convert_inlines(inlines),
        blocks => convert_blocks(blocks),
    };
    let mut node = Node::new(node::LIST_ITEM).children(children);
    if let Some(checked) = item.checked {
        node = node.prop(prop::CHECKED, checked);
    }
    span_node(node, &item.span)
}

fn convert_inlines(inlines: &[Inline]) -> Vec<Node> {
    inlines.iter().map(convert_inline).collect()
}

fn convert_inline(inline: &Inline) -> Node {
    match inline {
        Inline::Text { content, span } => span_node(
            Node::new(node::TEXT).prop(prop::CONTENT, content.clone()),
            span,
        ),
        Inline::SoftBreak { span } => span_node(Node::new(node::SOFT_BREAK), span),
        Inline::HardBreak { style, span } => {
            let mut n = Node::new(node::LINE_BREAK);
            if *style == HardBreakStyle::Backslash {
                n = n.prop(prop::MD_BREAK_CHAR, "\\");
            }
            span_node(n, span)
        }
        Inline::Emphasis {
            marker,
            inlines,
            span,
        } => span_node(
            Node::new(node::EMPHASIS)
                .prop(
                    prop::MD_EMPHASIS_MARKER,
                    match marker {
                        EmphasisMarker::Asterisk => "*",
                        EmphasisMarker::Underscore => "_",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Inline::Strong {
            marker,
            inlines,
            span,
        } => span_node(
            Node::new(node::STRONG)
                .prop(
                    prop::MD_STRONG_MARKER,
                    match marker {
                        EmphasisMarker::Asterisk => "**",
                        EmphasisMarker::Underscore => "__",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Inline::Strikethrough {
            marker,
            inlines,
            span,
        } => span_node(
            Node::new(node::STRIKEOUT)
                .prop(
                    "md:strikeout_marker",
                    match marker {
                        StrikethroughMarker::Single => "~",
                        StrikethroughMarker::Double => "~~",
                    },
                )
                .children(convert_inlines(inlines)),
            span,
        ),
        Inline::Code { content, span } => span_node(
            Node::new(node::CODE).prop(prop::CONTENT, content.clone()),
            span,
        ),
        Inline::HtmlInline { content, span } => span_node(
            Node::new(node::RAW_INLINE)
                .prop(prop::FORMAT, "html")
                .prop(prop::CONTENT, content.clone()),
            span,
        ),
        Inline::Link {
            inlines,
            url,
            title,
            kind,
            span,
        } => {
            let n = Node::new(node::LINK).children(convert_inlines(inlines));
            span_node(link_props(n, url, title.as_deref(), kind), span)
        }
        Inline::Image {
            inlines,
            url,
            title,
            kind,
            span,
        } => {
            let mut n = Node::new(node::IMAGE).prop(prop::ALT, plain_text(inlines));
            // `alt` says all there is to say about a plain description.
            if !matches!(inlines.as_slice(), [] | [Inline::Text { .. }]) {
                n = n.children(convert_inlines(inlines));
            }
            span_node(link_props(n, url, title.as_deref(), kind), span)
        }
        Inline::FootnoteReference { label, span } => span_node(
            Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label.clone()),
            span,
        ),
        Inline::InlineMath { source, span } => span_node(
            Node::new("math_inline")
                .prop("math:format", "latex")
                .prop("math:source", source.clone()),
            span,
        ),
        Inline::DisplayMath { source, span } => span_node(
            Node::new("math_display")
                .prop("math:format", "latex")
                .prop("math:source", source.clone()),
            span,
        ),
    }
}

/// `md:link_kind` is only set for links not written inline.
fn link_props(mut node: Node, url: &str, title: Option<&str>, kind: &LinkKind) -> Node {
    node = node.prop(prop::URL, url);
    if let Some(title) = title {
        node = node.prop(prop::TITLE, title);
    }
    let (kind, label) = match kind {
        LinkKind::Inline => return node,
        LinkKind::Autolink => ("autolink", None),
        LinkKind::Full { label } => ("full", Some(label)),
        LinkKind::Collapsed { label } => ("collapsed", Some(label)),
        LinkKind::Shortcut { label } => ("shortcut", Some(label)),
    };
    node = node.prop("md:link_kind", kind);
    if let Some(label) = label {
        node = node.prop("md:link_label", label.clone());
    }
    node
}

fn span_node(mut node: Node, span: &commonmark_fmt::Span) -> Node {
    if *span != commonmark_fmt::Span::NONE {
        node.span = Some(Span {
            start: span.start,
            end: span.end,
        });
    }
    node
}
