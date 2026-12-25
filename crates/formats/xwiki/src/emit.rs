//! Serializing the AST: walks it and feeds the streaming writer.

use std::borrow::Cow;

use crate::ast::*;
use crate::events::{Event, borrowed};
use crate::writer::Writer;

/// Serialize a document to XWiki 2.1 source.
pub fn build(doc: &XwikiDoc) -> String {
    String::from_utf8_lossy(&emit(doc)).into_owned()
}

/// Serialize a document to XWiki 2.1 source, as bytes.
pub fn emit(doc: &XwikiDoc) -> Vec<u8> {
    emit_with_diagnostics(doc).0
}

/// Like [`emit`], and report what XWiki has no way to express and was therefore
/// written differently. A document that came from the parser has none of that.
pub fn emit_with_diagnostics(doc: &XwikiDoc) -> (Vec<u8>, Vec<Diagnostic>) {
    emit_blocks(&doc.blocks)
}

/// The source of one paragraph with this content.
#[cfg(feature = "rescribe")]
pub(crate) fn emit_inlines(inlines: &[Inline]) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::StartParagraph {
        params: Cow::Borrowed(&[]),
    });
    walk(vec![Work::Inlines(inlines.iter())], |event| {
        writer.write_event(event)
    });
    writer.write_event(Event::EndParagraph);
    writer.finish()
}

pub(crate) fn emit_blocks(blocks: &[Block]) -> (Vec<u8>, Vec<Diagnostic>) {
    let mut writer = Writer::new(Vec::new());
    walk(vec![Work::Blocks(blocks.iter())], |event| {
        writer.write_event(event)
    });
    let diagnostics = writer.take_diagnostics();
    (writer.finish(), diagnostics)
}

/// The text of inline content, without markup.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    walk(vec![Work::Inlines(inlines.iter())], |event| match event {
        Event::Text(s) => text.push_str(&s),
        Event::Verbatim { content, .. } => text.push_str(&content),
        Event::SoftBreak | Event::LineBreak => text.push('\n'),
        _ => {}
    });
    text
}

/// What is left to visit at one level of the tree.
enum Work<'a> {
    Blocks(std::slice::Iter<'a, Block>),
    Inlines(std::slice::Iter<'a, Inline>),
    Items(std::slice::Iter<'a, ListItem>),
    Definitions(std::slice::Iter<'a, DefinitionItem>),
    Rows(std::slice::Iter<'a, TableRow>),
    Cells(std::slice::Iter<'a, TableCell>),
    End(Event<'static>),
}

fn walk<'a>(mut work: Vec<Work<'a>>, mut visit: impl FnMut(Event<'a>)) {
    while let Some(top) = work.last_mut() {
        // The end event of the construct entered, and its content.
        let (end, content) = match top {
            Work::End(_) => {
                if let Some(Work::End(event)) = work.pop() {
                    visit(event);
                }
                continue;
            }
            Work::Blocks(blocks) => match blocks.next() {
                Some(block) => match enter_block(block, &mut visit) {
                    Some(entered) => entered,
                    None => continue,
                },
                None => {
                    work.pop();
                    continue;
                }
            },
            Work::Inlines(inlines) => match inlines.next() {
                Some(inline) => match enter_inline(inline, &mut visit) {
                    Some(entered) => entered,
                    None => continue,
                },
                None => {
                    work.pop();
                    continue;
                }
            },
            Work::Items(items) => {
                let Some(item) = items.next() else {
                    work.pop();
                    continue;
                };
                visit(Event::StartListItem {
                    params: borrowed(&item.params),
                });
                (Event::EndListItem, Work::Blocks(item.blocks.iter()))
            }
            Work::Definitions(items) => {
                let Some(item) = items.next() else {
                    work.pop();
                    continue;
                };
                visit(Event::StartDefinitionItem {
                    is_term: item.is_term,
                    params: borrowed(&item.params),
                });
                (Event::EndDefinitionItem, Work::Blocks(item.blocks.iter()))
            }
            Work::Rows(rows) => {
                let Some(row) = rows.next() else {
                    work.pop();
                    continue;
                };
                visit(Event::StartTableRow {
                    params: borrowed(&row.params),
                });
                (Event::EndTableRow, Work::Cells(row.cells.iter()))
            }
            Work::Cells(cells) => {
                let Some(cell) = cells.next() else {
                    work.pop();
                    continue;
                };
                visit(Event::StartTableCell {
                    is_header: cell.is_header,
                    bang: cell.bang,
                    params: borrowed(&cell.params),
                });
                (Event::EndTableCell, Work::Inlines(cell.inlines.iter()))
            }
        };
        work.push(Work::End(end));
        work.push(content);
    }
}

fn enter_block<'a>(
    block: &'a Block,
    visit: &mut impl FnMut(Event<'a>),
) -> Option<(Event<'static>, Work<'a>)> {
    let (start, end, content) = match block {
        Block::Heading {
            level,
            inlines,
            params,
            ..
        } => (
            Event::StartHeading {
                level: *level,
                params: borrowed(params),
            },
            Event::EndHeading,
            Work::Inlines(inlines.iter()),
        ),
        Block::Paragraph {
            inlines, params, ..
        } => (
            Event::StartParagraph {
                params: borrowed(params),
            },
            Event::EndParagraph,
            Work::Inlines(inlines.iter()),
        ),
        Block::Table { rows, params, .. } => (
            Event::StartTable {
                params: borrowed(params),
            },
            Event::EndTable,
            Work::Rows(rows.iter()),
        ),
        Block::List {
            ordered,
            items,
            params,
            ..
        } => (
            Event::StartList {
                ordered: *ordered,
                params: borrowed(params),
            },
            Event::EndList,
            Work::Items(items.iter()),
        ),
        Block::DefinitionList { items, params, .. } => (
            Event::StartDefinitionList {
                params: borrowed(params),
            },
            Event::EndDefinitionList,
            Work::Definitions(items.iter()),
        ),
        Block::Blockquote {
            children, params, ..
        } => (
            Event::StartBlockquote {
                params: borrowed(params),
            },
            Event::EndBlockquote,
            Work::Blocks(children.iter()),
        ),
        Block::Group { blocks, params, .. } => (
            Event::StartGroup {
                params: borrowed(params),
            },
            Event::EndGroup,
            Work::Blocks(blocks.iter()),
        ),
        Block::CodeBlock {
            content,
            language,
            params,
            closed,
            ..
        } => {
            visit(Event::CodeBlock {
                language: language.as_deref().map(Cow::Borrowed),
                params: borrowed(params),
                content: Cow::Borrowed(content),
                closed: *closed,
            });
            return None;
        }
        Block::VerbatimBlock {
            content,
            params,
            closed,
            ..
        } => {
            visit(Event::VerbatimBlock {
                params: borrowed(params),
                content: Cow::Borrowed(content),
                closed: *closed,
            });
            return None;
        }
        Block::HorizontalRule { params, .. } => {
            visit(Event::HorizontalRule {
                params: borrowed(params),
            });
            return None;
        }
        Block::MacroBlock {
            name,
            params,
            content,
            closed,
            ..
        } => {
            visit(Event::MacroBlock {
                name: Cow::Borrowed(name),
                params: Cow::Borrowed(params),
                content: content.as_deref().map(Cow::Borrowed),
                closed: *closed,
            });
            return None;
        }
        Block::EmptyLines { count, .. } => {
            visit(Event::EmptyLines { count: *count });
            return None;
        }
    };
    visit(start);
    Some((end, content))
}

fn enter_inline<'a>(
    inline: &'a Inline,
    visit: &mut impl FnMut(Event<'a>),
) -> Option<(Event<'static>, Work<'a>)> {
    let (start, end, content) = match inline {
        Inline::Bold(c, _) => (Event::StartBold, Event::EndBold, c),
        Inline::Italic(c, _) => (Event::StartItalic, Event::EndItalic, c),
        Inline::Underline(c, _) => (Event::StartUnderline, Event::EndUnderline, c),
        Inline::Strikeout(c, _) => (Event::StartStrikeout, Event::EndStrikeout, c),
        Inline::Superscript(c, _) => (Event::StartSuperscript, Event::EndSuperscript, c),
        Inline::Subscript(c, _) => (Event::StartSubscript, Event::EndSubscript, c),
        Inline::Monospace(c, _) => (Event::StartMonospace, Event::EndMonospace, c),
        Inline::Format {
            params, children, ..
        } => (
            Event::StartFormat {
                params: borrowed(params),
            },
            Event::EndFormat,
            children,
        ),
        Inline::Link {
            url,
            label,
            params,
            freestanding,
            ..
        } => (
            Event::StartLink {
                url: Cow::Borrowed(url),
                params: borrowed(params),
                freestanding: *freestanding,
            },
            Event::EndLink,
            label,
        ),
        Inline::CaptionedImage {
            url,
            alt,
            params,
            caption,
            ..
        } => {
            visit(Event::StartCaptionedImage {
                url: Cow::Borrowed(url),
                alt: alt.as_deref().map(Cow::Borrowed),
                params: borrowed(params),
            });
            return Some((Event::EndCaptionedImage, Work::Blocks(caption.iter())));
        }
        Inline::Group { blocks, params, .. } => {
            visit(Event::StartGroup {
                params: borrowed(params),
            });
            return Some((Event::EndGroup, Work::Blocks(blocks.iter())));
        }
        Inline::Text(text, _) => {
            visit(Event::Text(Cow::Borrowed(text)));
            return None;
        }
        Inline::Verbatim {
            content, closed, ..
        } => {
            visit(Event::Verbatim {
                content: Cow::Borrowed(content),
                closed: *closed,
            });
            return None;
        }
        Inline::Image {
            url,
            alt,
            params,
            freestanding,
            ..
        } => {
            visit(Event::InlineImage {
                url: Cow::Borrowed(url),
                alt: alt.as_deref().map(Cow::Borrowed),
                params: borrowed(params),
                freestanding: *freestanding,
            });
            return None;
        }
        Inline::Macro {
            name,
            params,
            content,
            closed,
            ..
        } => {
            visit(Event::MacroInline {
                name: Cow::Borrowed(name),
                params: Cow::Borrowed(params),
                content: content.as_deref().map(Cow::Borrowed),
                closed: *closed,
            });
            return None;
        }
        Inline::LineBreak { .. } => {
            visit(Event::LineBreak);
            return None;
        }
        Inline::SoftBreak { .. } => {
            visit(Event::SoftBreak);
            return None;
        }
    };
    visit(start);
    Some((end, Work::Inlines(content.iter())))
}
