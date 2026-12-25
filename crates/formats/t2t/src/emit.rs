//! Writes a tree, by walking it into the streaming [`Writer`].

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

/// Write `doc` as txt2tags text.
///
/// Trees that the parser can produce come back unchanged. Others are written as close as the
/// format allows; see [`crate::writer`].
pub fn emit(doc: &T2tDoc) -> String {
    emit_with_losses(doc).0
}

/// Write `doc`, and say what doesn't read back as it was; see [`Writer::losses`].
pub fn emit_with_losses(doc: &T2tDoc) -> (String, Vec<&'static str>) {
    let mut w = Writer::new(Vec::new());
    w.write_event(Event::StartDocument);
    if doc.title.is_some() || doc.author.is_some() || doc.date.is_some() {
        w.write_event(Event::Header {
            title: doc.title.clone(),
            author: doc.author.clone(),
            date: doc.date.clone(),
        });
    }
    blocks(&doc.blocks, &mut w);
    w.write_event(Event::EndDocument);
    let losses = w.losses().to_vec();
    let text = String::from_utf8(w.finish()).expect("the writer only writes strings");
    (text, losses)
}

type Out = Writer<Vec<u8>>;

fn blocks(list: &[Block], w: &mut Out) {
    for b in list {
        block(b, w);
    }
}

fn block(block: &Block, w: &mut Out) {
    match block {
        Block::Paragraph { inlines, .. } => {
            w.write_event(Event::StartParagraph);
            write_inlines(inlines, w);
            w.write_event(Event::EndParagraph);
        }
        Block::Heading {
            level,
            numbered,
            label,
            inlines,
            ..
        } => {
            w.write_event(Event::StartHeading {
                level: *level,
                numbered: *numbered,
                label: label.as_deref().map(Into::into),
            });
            write_inlines(inlines, w);
            w.write_event(Event::EndHeading);
        }
        Block::CodeBlock {
            content, one_line, ..
        } => w.write_event(Event::CodeBlock {
            content: content.as_str().into(),
            one_line: *one_line,
        }),
        Block::RawBlock {
            content, one_line, ..
        } => w.write_event(Event::RawBlock {
            content: content.as_str().into(),
            one_line: *one_line,
        }),
        Block::TaggedBlock {
            content, one_line, ..
        } => w.write_event(Event::TaggedBlock {
            content: content.as_str().into(),
            one_line: *one_line,
        }),
        Block::Blockquote { children, .. } => {
            w.write_event(Event::StartBlockquote);
            blocks(children, w);
            w.write_event(Event::EndBlockquote);
        }
        Block::List { ordered, items, .. } => {
            w.write_event(Event::StartList { ordered: *ordered });
            for item in items {
                w.write_event(Event::StartListItem);
                blocks(item, w);
                w.write_event(Event::EndListItem);
            }
            w.write_event(Event::EndList);
        }
        Block::Table { rows, centered, .. } => {
            w.write_event(Event::StartTable {
                centered: *centered,
            });
            for row in rows {
                table_row(row, w);
            }
            w.write_event(Event::EndTable);
        }
        Block::HorizontalRule { marks, .. } => w.write_event(Event::HorizontalRule {
            marks: marks.as_str().into(),
        }),
        Block::DefinitionList { items, .. } => {
            w.write_event(Event::StartDefinitionList);
            for (term, description) in items {
                w.write_event(Event::StartDefinitionTerm);
                write_inlines(term, w);
                w.write_event(Event::EndDefinitionTerm);
                w.write_event(Event::StartDefinitionDesc);
                blocks(description, w);
                w.write_event(Event::EndDefinitionDesc);
            }
            w.write_event(Event::EndDefinitionList);
        }
        Block::Comment { content, kind, .. } => comment(content, *kind, w),
    }
}

fn comment(content: &str, kind: CommentKind, w: &mut Out) {
    w.write_event(Event::Comment {
        content: content.into(),
        kind,
    });
}

fn table_row(row: &TableRow, w: &mut Out) {
    w.write_event(Event::StartTableRow {
        header: row.is_header,
        border: row.border,
    });
    for cell in &row.cells {
        w.write_event(Event::StartTableCell {
            align: cell.align,
            colspan: cell.colspan,
        });
        write_inlines(&cell.inlines, w);
        w.write_event(Event::EndTableCell);
    }
    w.write_event(Event::EndTableRow);
    for c in &row.comments {
        comment(&c.content, c.kind, w);
    }
}

fn write_inlines(inlines: &[Inline], w: &mut Out) {
    for inline in inlines {
        write_inline(inline, w);
    }
}

fn write_inline(inline: &Inline, w: &mut Out) {
    let (children, start, end) = match inline {
        Inline::Bold(children, _) => (children, Event::StartBold, Event::EndBold),
        Inline::Italic(children, _) => (children, Event::StartItalic, Event::EndItalic),
        Inline::Underline(children, _) => (children, Event::StartUnderline, Event::EndUnderline),
        Inline::Strikethrough(children, _) => {
            (children, Event::StartStrikethrough, Event::EndStrikethrough)
        }
        Inline::Link {
            url,
            children,
            bare,
            ..
        } => (
            children,
            Event::StartLink {
                url: url.as_str().into(),
                bare: *bare,
            },
            Event::EndLink,
        ),
        Inline::Text(s, _) => return w.write_event(Event::Text(s.as_str().into())),
        Inline::Code(s, _) => return w.write_event(Event::Code(s.as_str().into())),
        Inline::Verbatim(s, _) => return w.write_event(Event::Verbatim(s.as_str().into())),
        Inline::Tagged(s, _) => return w.write_event(Event::Tagged(s.as_str().into())),
        Inline::Macro(s, _) => return w.write_event(Event::Macro(s.as_str().into())),
        Inline::Image { url, .. } => {
            return w.write_event(Event::Image {
                src: url.as_str().into(),
            });
        }
        Inline::LineBreak(_) => return w.write_event(Event::LineBreak),
        Inline::SoftBreak(_) => return w.write_event(Event::SoftBreak),
        Inline::Comment { content, kind, .. } => return comment(content, *kind, w),
        Inline::RawArea {
            content, one_line, ..
        } => {
            return w.write_event(Event::RawBlock {
                content: content.as_str().into(),
                one_line: *one_line,
            });
        }
        Inline::TaggedArea {
            content, one_line, ..
        } => {
            return w.write_event(Event::TaggedBlock {
                content: content.as_str().into(),
                one_line: *one_line,
            });
        }
    };
    w.write_event(start);
    write_inlines(children, w);
    w.write_event(end);
}
