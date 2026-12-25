//! From the txt2tags tree to a `Document`.

use super::*;
use crate::{Block, CellAlign, CommentKind, Inline, TableRow};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, PropValue,
    Properties, Severity, WarningKind,
};
use rescribe_std::{node, prop};

/// Parse txt2tags markup.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse txt2tags markup with custom options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = crate::parse::parse(input);
    let mut metadata = Properties::new();
    for (key, value) in [
        (prop::TITLE, doc.title),
        ("author", doc.author),
        (prop::DATE, doc.date),
    ] {
        if let Some(value) = value {
            metadata.set(key, value);
        }
    }
    let root = Node::new(node::DOCUMENT).children(blocks(&doc.blocks));
    let document = Document::new().with_content(root).with_metadata(metadata);
    let warnings = diagnostics
        .into_iter()
        .map(|d| {
            let kind = WarningKind::Simplified(d.code.to_string());
            FidelityWarning::new(Severity::Minor, kind, d.message).at(rescribe_core::Span {
                start: d.span.start,
                end: d.span.end,
            })
        })
        .collect();
    Ok(ConversionResult::with_warnings(document, warnings))
}

fn blocks(blocks: &[Block]) -> Vec<Node> {
    blocks.iter().map(block).collect()
}

fn inlines(inlines: &[Inline]) -> Vec<Node> {
    inlines.iter().map(inline).collect()
}

fn flag(node: Node, key: &str, value: bool) -> Node {
    if value { node.prop(key, true) } else { node }
}

fn content(kind: &str, content: &str) -> Node {
    Node::new(kind).prop(prop::CONTENT, content.to_string())
}

fn comment(node_kind: &str, text: &str, kind: CommentKind) -> Node {
    content(node_kind, text)
        .prop(prop::FORMAT, "t2t")
        .prop(COMMENT, comment_kind(kind))
}

fn comment_kind(kind: CommentKind) -> &'static str {
    match kind {
        CommentKind::Line => "line",
        CommentKind::Area => "area",
        CommentKind::Setting => "setting",
    }
}

fn block(block: &Block) -> Node {
    match block {
        Block::Paragraph {
            inlines: children, ..
        } => Node::new(node::PARAGRAPH).children(inlines(children)),
        Block::Heading {
            level,
            numbered,
            label,
            inlines: children,
            ..
        } => {
            let mut heading = Node::new(node::HEADING)
                .prop(prop::LEVEL, i64::from(*level))
                .children(inlines(children));
            if let Some(label) = label {
                heading = heading.prop(prop::ID, label.clone());
            }
            flag(heading, NUMBERED, *numbered)
        }
        Block::CodeBlock {
            content: text,
            one_line,
            ..
        } => flag(content(node::CODE_BLOCK, text), ONE_LINE, *one_line),
        Block::RawBlock {
            content: text,
            one_line,
            ..
        } => {
            let paragraph = Node::new(node::PARAGRAPH)
                .prop(RAW, true)
                .child(content(node::TEXT, text));
            flag(paragraph, ONE_LINE, *one_line)
        }
        Block::TaggedBlock {
            content: text,
            one_line,
            ..
        } => {
            let raw = content(node::RAW_BLOCK, text).prop(TAGGED, true);
            flag(raw, ONE_LINE, *one_line)
        }
        Block::Blockquote { children, .. } => {
            Node::new(node::BLOCKQUOTE).children(blocks(children))
        }
        Block::List { ordered, items, .. } => Node::new(node::LIST)
            .prop(prop::ORDERED, *ordered)
            .children(
                items
                    .iter()
                    .map(|item| Node::new(node::LIST_ITEM).children(blocks(item))),
            ),
        Block::Table { rows, centered, .. } => flag(
            Node::new(node::TABLE).children(rows.iter().map(row)),
            CENTERED,
            *centered,
        ),
        Block::HorizontalRule { marks, .. } => {
            Node::new(node::HORIZONTAL_RULE).prop(MARKS, marks.clone())
        }
        Block::DefinitionList { items, .. } => Node::new(node::DEFINITION_LIST).children(
            items.iter().flat_map(|(term, description)| {
                [
                    Node::new(node::DEFINITION_TERM).children(inlines(term)),
                    Node::new(node::DEFINITION_DESC).children(blocks(description)),
                ]
            }),
        ),
        Block::Comment {
            content: text,
            kind,
            ..
        } => comment(node::RAW_BLOCK, text, *kind),
    }
}

fn row(row: &TableRow) -> Node {
    let kind = if row.is_header {
        node::TABLE_HEADER
    } else {
        node::TABLE_CELL
    };
    let cells = row.cells.iter().map(|cell| {
        let mut node = Node::new(kind).children(inlines(&cell.inlines));
        match cell.align {
            CellAlign::Left => {}
            CellAlign::Center => node = node.prop(prop::STYLE_ALIGN, "center"),
            CellAlign::Right => node = node.prop(prop::STYLE_ALIGN, "right"),
        }
        if cell.colspan > 1 {
            node = node.prop(prop::COLSPAN, cell.colspan as i64);
        }
        node
    });
    let mut node = Node::new(node::TABLE_ROW).children(cells);
    if !row.comments.is_empty() {
        let comments = row
            .comments
            .iter()
            .flat_map(|c| [comment_kind(c.kind), c.content.as_str()])
            .map(|s| PropValue::String(s.to_string()))
            .collect();
        node = node.prop(COMMENTS, PropValue::List(comments));
    }
    flag(node, BORDER, row.border)
}

fn inline(inline: &Inline) -> Node {
    match inline {
        Inline::Text(s, _) => content(node::TEXT, s),
        Inline::Bold(children, _) => Node::new(node::STRONG).children(inlines(children)),
        Inline::Italic(children, _) => Node::new(node::EMPHASIS).children(inlines(children)),
        Inline::Underline(children, _) => Node::new(node::UNDERLINE).children(inlines(children)),
        Inline::Strikethrough(children, _) => {
            Node::new(node::STRIKEOUT).children(inlines(children))
        }
        Inline::Code(s, _) => content(node::CODE, s),
        Inline::Link {
            url,
            children,
            bare,
            ..
        } => {
            let full = full_url(url);
            let mut link = Node::new(node::LINK).children(inlines(children));
            if full != *url {
                link = link.prop(SOURCE_URL, url.clone());
            }
            flag(link.prop(prop::URL, full), BARE, *bare)
        }
        Inline::Image { url, .. } => Node::new(node::IMAGE).prop(prop::URL, url.clone()),
        Inline::LineBreak(_) => Node::new(node::LINE_BREAK),
        Inline::SoftBreak(_) => Node::new(node::SOFT_BREAK),
        Inline::Verbatim(s, _) => content(node::TEXT, s).prop(RAW, true),
        Inline::Tagged(s, _) => content(node::RAW_INLINE, s).prop(TAGGED, true),
        Inline::Macro(s, _) => content(node::RAW_INLINE, s)
            .prop(prop::FORMAT, "t2t")
            .prop(MACRO, true),
        Inline::Comment {
            content: text,
            kind,
            ..
        } => comment(node::RAW_INLINE, text, *kind),
        Inline::RawArea {
            content: text,
            one_line,
            ..
        } => {
            let text = content(node::TEXT, text).prop(RAW, true).prop(AREA, true);
            flag(text, ONE_LINE, *one_line)
        }
        Inline::TaggedArea {
            content: text,
            one_line,
            ..
        } => {
            let raw = content(node::RAW_INLINE, text).prop(TAGGED, true);
            flag(raw.prop(AREA, true), ONE_LINE, *one_line)
        }
    }
}

/// txt2tags adds the protocol to `www.` and `ftp.` addresses and to e-mail addresses.
fn full_url(url: &str) -> String {
    let starts_with = |prefix: &str| {
        url.get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    };
    if ["www.", "www2.", "www3."].into_iter().any(starts_with) {
        format!("http://{url}")
    } else if starts_with("ftp.") {
        format!("ftp://{url}")
    } else if url.contains('@') && crate::inline::is_email(url) {
        format!("mailto:{url}")
    } else {
        url.to_string()
    }
}
