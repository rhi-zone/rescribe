//! The builder writer: walks the AST and feeds [`Writer`].

use std::borrow::Cow;
use std::slice::Iter;

use crate::ast::*;
use crate::events::Event;

#[cfg(feature = "writer-builder")]
pub(crate) fn emit(doc: &ZimwikiDoc) -> Vec<u8> {
    let mut writer = crate::writer::Writer::new(Vec::new());
    walk(doc, &mut |event| writer.write_event(event));
    writer.finish()
}

enum Step<'a> {
    Blocks(Iter<'a, Block>),
    Items(Iter<'a, ListItem>),
}

/// Calls `sink` with the events of `doc`.
pub(crate) fn walk<'a>(doc: &'a ZimwikiDoc, sink: &mut impl FnMut(Event<'a>)) {
    for header in &doc.headers {
        sink(Event::Header {
            name: header.name.clone(),
            value: Cow::Borrowed(&header.value),
        });
    }
    walk_blocks(&doc.blocks, sink);
}

/// Calls `sink` with the events of `blocks`. Keeps its own stack, since lists
/// may be nested deeper than the call stack allows.
pub(crate) fn walk_blocks<'a>(blocks: &'a [Block], sink: &mut impl FnMut(Event<'a>)) {
    let mut stack = vec![Step::Blocks(blocks.iter())];
    while let Some(step) = stack.last_mut() {
        match step {
            Step::Blocks(blocks) => match blocks.next() {
                Some(Block::List {
                    ordered,
                    indent,
                    items,
                    ..
                }) => {
                    sink(Event::StartList {
                        ordered: *ordered,
                        indent: *indent,
                    });
                    stack.push(Step::Items(items.iter()));
                }
                Some(block) => walk_block(block, sink),
                None => {
                    stack.pop();
                    if !stack.is_empty() {
                        sink(Event::EndListItem);
                    }
                }
            },
            Step::Items(items) => match items.next() {
                Some(item) => {
                    sink(Event::StartListItem {
                        marker: item.marker.clone(),
                    });
                    stack.push(Step::Blocks(item.children.iter()));
                }
                None => {
                    stack.pop();
                    sink(Event::EndList);
                }
            },
        }
    }
}

fn walk_block<'a>(block: &'a Block, sink: &mut impl FnMut(Event<'a>)) {
    match block {
        Block::Paragraph {
            indent, inlines, ..
        } => {
            sink(Event::StartParagraph { indent: *indent });
            walk_inlines(inlines, sink);
            sink(Event::EndParagraph);
        }
        Block::Heading { level, inlines, .. } => {
            sink(Event::StartHeading { level: *level });
            walk_inlines(inlines, sink);
            sink(Event::EndHeading);
        }
        Block::CodeBlock {
            indent, content, ..
        } => sink(Event::CodeBlock {
            indent: *indent,
            content: Cow::Borrowed(content),
        }),
        Block::Object {
            indent,
            object_type,
            params,
            content,
            ..
        } => sink(Event::Object {
            indent: *indent,
            object_type: Cow::Borrowed(object_type),
            params: Cow::Borrowed(params),
            content: Cow::Borrowed(content),
        }),
        // `walk` handles lists.
        Block::List { .. } => {}
        Block::Table { columns, rows, .. } => {
            sink(Event::StartTable {
                columns: columns.clone(),
            });
            for row in rows {
                sink(Event::StartTableRow);
                for cell in &row.cells {
                    sink(Event::StartTableCell);
                    walk_inlines(&cell.inlines, sink);
                    sink(Event::EndTableCell);
                }
                sink(Event::EndTableRow);
            }
            sink(Event::EndTable);
        }
        Block::HorizontalRule { .. } => sink(Event::HorizontalRule),
    }
}

fn walk_inlines<'a>(inlines: &'a [Inline], sink: &mut impl FnMut(Event<'a>)) {
    for inline in inlines {
        let (start, children, end) = match inline {
            Inline::Bold(children, _) => (Event::StartBold, children, Event::EndBold),
            Inline::Italic(children, _) => (Event::StartItalic, children, Event::EndItalic),
            Inline::Underline(children, _) => {
                (Event::StartUnderline, children, Event::EndUnderline)
            }
            Inline::Strikethrough(children, _) => {
                (Event::StartStrikethrough, children, Event::EndStrikethrough)
            }
            Inline::Subscript(children, _) => {
                (Event::StartSubscript, children, Event::EndSubscript)
            }
            Inline::Superscript(children, _) => {
                (Event::StartSuperscript, children, Event::EndSuperscript)
            }
            Inline::Link {
                url,
                children,
                autolink,
                ..
            } => (
                Event::StartLink {
                    url: Cow::Borrowed(url),
                    autolink: *autolink,
                },
                children,
                Event::EndLink,
            ),
            Inline::Text(text, _) => {
                sink(Event::Text(Cow::Borrowed(text)));
                continue;
            }
            Inline::Code(text, _) => {
                sink(Event::InlineCode(Cow::Borrowed(text)));
                continue;
            }
            Inline::Image {
                url, options, alt, ..
            } => {
                sink(Event::InlineImage {
                    url: Cow::Borrowed(url),
                    options: options.as_deref().map(Cow::Borrowed),
                    alt: alt.as_deref().map(Cow::Borrowed),
                });
                continue;
            }
            Inline::Anchor { name, .. } => {
                sink(Event::Anchor {
                    name: Cow::Borrowed(name),
                });
                continue;
            }
            Inline::Tag { name, .. } => {
                sink(Event::Tag {
                    name: Cow::Borrowed(name),
                });
                continue;
            }
            Inline::LineBreak { .. } => {
                sink(Event::LineBreak);
                continue;
            }
        };
        sink(start);
        walk_inlines(children, sink);
        sink(end);
    }
}
