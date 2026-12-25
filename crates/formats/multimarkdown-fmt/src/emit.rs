//! MultiMarkdown emitter: walks an [`MmdDoc`] and writes it with [`Writer`].

use std::iter::Peekable;
use std::slice::Iter;

use crate::ast::*;
use crate::events::{CmEvent, Event};
use crate::writer::Writer;

/// Emit a document as MultiMarkdown.
///
/// Parsing the result gives back `doc`, spans aside, for any document that came
/// from the parser.
pub(crate) fn emit(doc: &MmdDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    if !doc.metadata.is_empty() {
        writer.write_event(Event::StartMetadata {
            style: doc.metadata_style,
        });
        for entry in &doc.metadata {
            writer.write_event(Event::Metadata {
                key: entry.key.as_str().into(),
                value: entry.value.as_str().into(),
            });
        }
        writer.write_event(Event::EndMetadata);
    }
    if let Some(front_matter) = &doc.front_matter {
        writer.write_event(Event::Cm(CmEvent::FrontMatter {
            kind: front_matter.kind,
            content: front_matter.content.as_str().into(),
        }));
    }
    let mut defs = doc.link_defs.iter().peekable();
    walk(&doc.blocks, &mut defs, &mut writer);
    write_defs(&mut defs, None, &mut writer);
    // Writing to a Vec doesn't fail.
    writer.finish().unwrap_or_default()
}

/// Write the link definitions that come before an offset, or all.
fn write_defs(
    defs: &mut Peekable<Iter<'_, LinkDef>>,
    before: Option<usize>,
    writer: &mut Writer<Vec<u8>>,
) {
    while let Some(def) = defs.next_if(|def| {
        before.is_none_or(|before| def.span != Span::NONE && def.span.start < before)
    }) {
        writer.write_event(Event::Cm(CmEvent::LinkDef {
            label: def.label.as_str().into(),
            url: def.url.as_str().into(),
            title: def.title.as_deref().map(Into::into),
        }));
    }
}

/// What is left to write: siblings, or the end of their parent. A stack of these
/// stands in for recursion, which deep nesting would overflow.
enum Pending<'a> {
    Blocks(Iter<'a, MmdBlock>),
    Inlines(Iter<'a, MmdInline>),
    Items(Iter<'a, MmdListItem>),
    Rows(Iter<'a, MmdTableRow>),
    Cells(Iter<'a, MmdTableCell>),
    Groups(Iter<'a, MmdDefinitionListItem>),
    Definitions(Iter<'a, Vec<MmdBlock>>),
    /// The end of a leaf, span or list.
    End(Event<'a>),
    /// The end of a container, with that of its span.
    EndContainer(CmEvent<'a>, usize),
}

fn walk<'a>(
    blocks: &'a [MmdBlock],
    defs: &mut Peekable<Iter<'a, LinkDef>>,
    writer: &mut Writer<Vec<u8>>,
) {
    // Link definitions in a definition list come after it, as in the events of
    // `commonmark-fmt`.
    let mut definition_lists = 0usize;
    let mut stack = vec![Pending::Blocks(blocks.iter())];
    while let Some(mut top) = stack.pop() {
        // Take a sibling, and put the rest back beneath its children.
        macro_rules! next {
            ($iter:expr) => {
                match $iter.next() {
                    Some(node) => {
                        stack.push(top);
                        node
                    }
                    None => continue,
                }
            };
        }
        match &mut top {
            Pending::End(_) => {
                if let Pending::End(event) = top {
                    if event == Event::Cm(CmEvent::EndDefinitionList) {
                        definition_lists -= 1;
                    }
                    writer.write_event(event);
                }
            }
            Pending::EndContainer(_, end) => {
                if definition_lists == 0 {
                    write_defs(defs, Some(*end), writer);
                }
                if let Pending::EndContainer(event, _) = top {
                    writer.write_event(Event::Cm(event));
                }
            }
            Pending::Blocks(iter) => {
                let block = next!(iter);
                if definition_lists == 0 {
                    write_defs(defs, Some(block.span().start), writer);
                }
                if matches!(block, MmdBlock::DefinitionList { .. }) {
                    definition_lists += 1;
                }
                start_block(block, writer, &mut stack);
            }
            Pending::Inlines(iter) => {
                let inline = next!(iter);
                start_inline(inline, writer, &mut stack);
            }
            Pending::Items(iter) => {
                let item = next!(iter);
                writer.write_event(Event::Cm(CmEvent::StartItem {
                    number: None,
                    checked: item.checked,
                }));
                stack.push(Pending::EndContainer(CmEvent::EndItem, item.span.end));
                stack.push(Pending::Blocks(item.blocks.iter()));
            }
            Pending::Rows(iter) => {
                let row = next!(iter);
                writer.write_event(Event::Cm(CmEvent::StartTableRow));
                stack.push(Pending::End(Event::Cm(CmEvent::EndTableRow)));
                stack.push(Pending::Cells(row.cells.iter()));
            }
            Pending::Cells(iter) => {
                let cell = next!(iter);
                writer.write_event(Event::Cm(CmEvent::StartTableCell));
                stack.push(Pending::End(Event::Cm(CmEvent::EndTableCell)));
                stack.push(Pending::Inlines(cell.inlines.iter()));
            }
            Pending::Groups(iter) => {
                let group = next!(iter);
                writer.write_event(Event::Cm(CmEvent::StartDefinitionListTitle));
                stack.push(Pending::Definitions(group.definitions.iter()));
                stack.push(Pending::End(Event::Cm(CmEvent::EndDefinitionListTitle)));
                stack.push(Pending::Inlines(group.term.iter()));
            }
            Pending::Definitions(iter) => {
                let blocks = next!(iter);
                writer.write_event(Event::Cm(CmEvent::StartDefinitionListDefinition));
                stack.push(Pending::End(Event::Cm(
                    CmEvent::EndDefinitionListDefinition,
                )));
                stack.push(Pending::Blocks(blocks.iter()));
            }
        }
    }
}

fn start_block<'a>(
    block: &'a MmdBlock,
    writer: &mut Writer<Vec<u8>>,
    stack: &mut Vec<Pending<'a>>,
) {
    let (start, end, children) = match block {
        MmdBlock::Paragraph { inlines, .. } => (
            Event::Cm(CmEvent::StartParagraph),
            Event::Cm(CmEvent::EndParagraph),
            Pending::Inlines(inlines.iter()),
        ),
        MmdBlock::Heading {
            level,
            style,
            inlines,
            anchor,
            ..
        } => (
            Event::StartHeading {
                level: *level,
                style: *style,
                anchor: anchor.as_deref().map(Into::into),
            },
            Event::Cm(CmEvent::EndHeading { level: *level }),
            Pending::Inlines(inlines.iter()),
        ),
        MmdBlock::NoteDefinition {
            kind,
            label,
            content,
            ..
        } => (
            Event::StartNoteDefinition {
                kind: *kind,
                label: label.into(),
            },
            Event::EndNoteDefinition,
            Pending::Inlines(content.iter()),
        ),
        MmdBlock::Blockquote { blocks, span } => {
            writer.write_event(Event::Cm(CmEvent::StartBlockquote));
            stack.push(Pending::EndContainer(CmEvent::EndBlockquote, span.end));
            stack.push(Pending::Blocks(blocks.iter()));
            return;
        }
        MmdBlock::FootnoteDefinition {
            label,
            blocks,
            span,
        } => {
            writer.write_event(Event::Cm(CmEvent::StartFootnoteDefinition {
                label: label.into(),
            }));
            stack.push(Pending::EndContainer(
                CmEvent::EndFootnoteDefinition,
                span.end,
            ));
            stack.push(Pending::Blocks(blocks.iter()));
            return;
        }
        MmdBlock::List {
            kind, items, tight, ..
        } => (
            Event::Cm(CmEvent::StartList {
                kind: *kind,
                tight: *tight,
            }),
            Event::Cm(CmEvent::EndList),
            Pending::Items(items.iter()),
        ),
        MmdBlock::DefinitionList { items, tight, .. } => (
            Event::Cm(CmEvent::StartDefinitionList { tight: *tight }),
            Event::Cm(CmEvent::EndDefinitionList),
            Pending::Groups(items.iter()),
        ),
        MmdBlock::Table {
            alignments,
            head,
            rows,
            ..
        } => {
            writer.write_event(Event::Cm(CmEvent::StartTable {
                alignments: alignments.clone(),
            }));
            stack.push(Pending::End(Event::Cm(CmEvent::EndTable)));
            stack.push(Pending::Rows(rows.iter()));
            stack.push(Pending::End(Event::Cm(CmEvent::EndTableHead)));
            stack.push(Pending::Rows(std::slice::from_ref(head).iter()));
            return;
        }
        MmdBlock::CodeBlock {
            language,
            content,
            style,
            ..
        } => {
            return writer.write_event(Event::Cm(CmEvent::CodeBlock {
                language: language.as_deref().map(Into::into),
                content: content.into(),
                style: *style,
            }));
        }
        MmdBlock::HtmlBlock { content, .. } => {
            return writer.write_event(Event::Cm(CmEvent::HtmlBlock(content.into())));
        }
        MmdBlock::ThematicBreak { marker, .. } => {
            return writer.write_event(Event::Cm(CmEvent::ThematicBreak { marker: *marker }));
        }
    };
    writer.write_event(start);
    stack.push(Pending::End(end));
    stack.push(children);
}

fn start_inline<'a>(
    inline: &'a MmdInline,
    writer: &mut Writer<Vec<u8>>,
    stack: &mut Vec<Pending<'a>>,
) {
    let (start, end, children) = match inline {
        MmdInline::Emphasis {
            marker, inlines, ..
        } => (
            Event::Cm(CmEvent::StartEmphasis { marker: *marker }),
            Event::Cm(CmEvent::EndEmphasis),
            inlines,
        ),
        MmdInline::Strong {
            marker, inlines, ..
        } => (
            Event::Cm(CmEvent::StartStrong { marker: *marker }),
            Event::Cm(CmEvent::EndStrong),
            inlines,
        ),
        MmdInline::Strikethrough { inlines, .. } => (
            Event::Cm(CmEvent::StartStrikethrough {
                marker: commonmark_fmt::StrikethroughMarker::Double,
            }),
            Event::Cm(CmEvent::EndStrikethrough),
            inlines,
        ),
        MmdInline::Superscript { style, inlines, .. } => (
            Event::StartSuperscript { style: *style },
            Event::EndSuperscript,
            inlines,
        ),
        MmdInline::Subscript { style, inlines, .. } => (
            Event::StartSubscript { style: *style },
            Event::EndSubscript,
            inlines,
        ),
        MmdInline::Link {
            inlines,
            url,
            title,
            kind,
            ..
        } => (
            Event::Cm(CmEvent::StartLink {
                url: url.into(),
                title: title.as_deref().map(Into::into),
                kind: kind.as_ref().map(Into::into),
            }),
            Event::Cm(CmEvent::EndLink),
            inlines,
        ),
        MmdInline::Image {
            inlines,
            url,
            title,
            kind,
            ..
        } => (
            Event::Cm(CmEvent::StartImage {
                url: url.into(),
                title: title.as_deref().map(Into::into),
                kind: kind.as_ref().map(Into::into),
            }),
            Event::Cm(CmEvent::EndImage),
            inlines,
        ),
        MmdInline::Citation { locator, label, .. } => (
            Event::StartCitation {
                label: label.into(),
            },
            Event::EndCitation,
            locator,
        ),
        MmdInline::Note { kind, inlines, .. } => {
            (Event::StartNote { kind: *kind }, Event::EndNote, inlines)
        }
        MmdInline::CrossReference {
            inlines, collapsed, ..
        } => (
            Event::StartCrossReference {
                collapsed: *collapsed,
            },
            Event::EndCrossReference,
            inlines,
        ),
        MmdInline::Text { content, .. } => {
            return writer.write_event(Event::Cm(CmEvent::Text(content.into())));
        }
        MmdInline::SoftBreak { .. } => return writer.write_event(Event::Cm(CmEvent::SoftBreak)),
        MmdInline::HardBreak { style, .. } => {
            return writer.write_event(Event::Cm(CmEvent::HardBreak { style: *style }));
        }
        MmdInline::Code { content, .. } => {
            return writer.write_event(Event::Cm(CmEvent::Code(content.into())));
        }
        MmdInline::HtmlInline { content, .. } => {
            return writer.write_event(Event::Cm(CmEvent::HtmlInline(content.into())));
        }
        MmdInline::FootnoteReference { label, .. } => {
            return writer.write_event(Event::Cm(CmEvent::FootnoteReference {
                label: label.into(),
            }));
        }
        MmdInline::InlineMath { source, style, .. } => {
            return writer.write_event(match style {
                MathStyle::Dollars => Event::Cm(CmEvent::InlineMath(source.into())),
                MathStyle::Backslashes => Event::Math {
                    display: false,
                    source: source.into(),
                },
            });
        }
        MmdInline::DisplayMath { source, style, .. } => {
            return writer.write_event(match style {
                MathStyle::Dollars => Event::Cm(CmEvent::DisplayMath(source.into())),
                MathStyle::Backslashes => Event::Math {
                    display: true,
                    source: source.into(),
                },
            });
        }
    };
    writer.write_event(start);
    stack.push(Pending::End(end));
    stack.push(Pending::Inlines(children.iter()));
}
