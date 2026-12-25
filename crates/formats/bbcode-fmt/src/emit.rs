//! Full-tree writing: walks the AST and calls the formatter that the
//! streaming writer uses too.

use crate::ast::{BbcodeDoc, Block, Inline};
use crate::syntax::{BlockKind, FormatKind, UriKind};
use crate::writer::Formatter;

pub(crate) fn emit(doc: &BbcodeDoc) -> String {
    let mut out = Formatter::default();
    blocks(&doc.blocks, &mut out);
    out.finish()
}

fn blocks(children: &[Block], out: &mut Formatter) {
    for child in children {
        block(child, out);
    }
}

fn inlines(children: &[Inline], out: &mut Formatter) {
    for child in children {
        inline(child, out);
    }
}

fn block(block: &Block, out: &mut Formatter) {
    let (kind, tag, children) = match block {
        Block::Paragraph {
            inlines: children, ..
        } => {
            out.open_paragraph();
            inlines(children, out);
            out.close();
            return;
        }
        Block::BlankLines { count, .. } => return out.blank_lines(*count),
        Block::CodeBlock { tag, content, .. } => return out.code_block(tag, content),
        Block::Preformatted { tag, content, .. } => return out.preformatted(tag, content),
        Block::HorizontalRule {
            tag, has_end_tag, ..
        } => return out.rule(tag, *has_end_tag),
        Block::Heading {
            level,
            tag,
            children,
            ..
        } => {
            out.open_heading(*level, tag);
            inlines(children, out);
            out.close();
            return;
        }
        Block::List { tag, items, .. } => {
            out.open_block(BlockKind::List, false, tag);
            for item in items {
                out.open_block(BlockKind::Item, false, &item.tag);
                blocks(&item.children, out);
                out.close();
            }
            out.close();
            return;
        }
        Block::Table { tag, rows, .. } => {
            out.open_block(BlockKind::Table, false, tag);
            for row in rows {
                out.open_block(BlockKind::Row, false, &row.tag);
                for cell in &row.cells {
                    out.open_block(BlockKind::Cell, cell.is_header, &cell.tag);
                    blocks(&cell.children, out);
                    out.close();
                }
                out.close();
            }
            out.close();
            return;
        }
        Block::Blockquote { tag, children, .. } => (BlockKind::Quote, tag, children),
        Block::Alignment {
            kind,
            tag,
            children,
            ..
        } => (BlockKind::Align(*kind), tag, children),
        Block::Spoiler { tag, children, .. } => (BlockKind::Spoiler, tag, children),
        Block::Indent { tag, children, .. } => (BlockKind::Indent, tag, children),
    };
    out.open_block(kind, false, tag);
    blocks(children, out);
    out.close();
}

fn inline(inline: &Inline, out: &mut Formatter) {
    let (kind, tag, children) = match inline {
        Inline::Text(text, _) => return out.text(text),
        Inline::LineBreak(_) => return out.line_break(),
        Inline::Code { tag, content, .. } => return out.inline_code(tag, content),
        Inline::Noparse { tag, content, .. } => return out.noparse(tag, content),
        Inline::BareLink { tag, url, .. } => return out.uri(UriKind::Url, tag, url),
        Inline::BareEmail { tag, addr, .. } => return out.uri(UriKind::Email, tag, addr),
        Inline::Image { tag, url, .. } => return out.image(tag, url.as_deref()),
        Inline::Media {
            name, tag, content, ..
        } => return out.media(name, tag, content),
        Inline::Span {
            name,
            tag,
            children,
            ..
        } => {
            out.open_span(name, tag);
            inlines(children, out);
            out.close();
            return;
        }
        Inline::Bold { tag, children, .. } => (FormatKind::Bold, tag, children),
        Inline::Italic { tag, children, .. } => (FormatKind::Italic, tag, children),
        Inline::Underline { tag, children, .. } => (FormatKind::Underline, tag, children),
        Inline::Strikethrough { tag, children, .. } => (FormatKind::Strikethrough, tag, children),
        Inline::Subscript { tag, children, .. } => (FormatKind::Subscript, tag, children),
        Inline::Superscript { tag, children, .. } => (FormatKind::Superscript, tag, children),
        Inline::Link { tag, children, .. } => (FormatKind::Link, tag, children),
        Inline::Email { tag, children, .. } => (FormatKind::Email, tag, children),
        Inline::Color { tag, children, .. } => (FormatKind::Color, tag, children),
        Inline::Size { tag, children, .. } => (FormatKind::Size, tag, children),
        Inline::Font { tag, children, .. } => (FormatKind::Font, tag, children),
    };
    out.open_format(kind, tag);
    inlines(children, out);
    out.close();
}
