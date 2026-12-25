//! Builder writer: feeds the events of an AST to the streaming [`Writer`].

use std::borrow::Cow;
use std::slice::Iter;

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

/// Siblings that are still to be written, or the end of their parent.
enum Todo<'a> {
    Blocks(Iter<'a, Block>),
    Items(Iter<'a, ListItem>),
    Rows(Iter<'a, TableRow>),
    Cells(Iter<'a, TableCell>),
    Inlines(Iter<'a, Inline>),
    End(Event<'static>),
}

/// Keeps its own stack, so that hand-built trees of any depth can be written.
pub(crate) fn emit(doc: &JiraDoc) -> Vec<u8> {
    let mut w = Writer::new(Vec::new());
    let mut stack = vec![Todo::Blocks(doc.blocks.iter())];
    while let Some(mut todo) = stack.pop() {
        let (start, children, end) = match &mut todo {
            Todo::End(event) => {
                w.write_event(event.clone());
                continue;
            }
            Todo::Blocks(iter) => match iter.next() {
                Some(b) => block(b),
                None => continue,
            },
            Todo::Inlines(iter) => match iter.next() {
                Some(i) => inline(i),
                None => continue,
            },
            Todo::Items(iter) => match iter.next() {
                Some(i) => (
                    Event::StartListItem,
                    Some(Todo::Blocks(i.children.iter())),
                    Some(Event::EndListItem),
                ),
                None => continue,
            },
            Todo::Rows(iter) => match iter.next() {
                Some(r) => (
                    Event::StartTableRow,
                    Some(Todo::Cells(r.cells.iter())),
                    Some(Event::EndTableRow),
                ),
                None => continue,
            },
            Todo::Cells(iter) => match iter.next() {
                Some(c) => (
                    Event::StartTableCell {
                        is_header: c.is_header,
                    },
                    Some(Todo::Blocks(c.children.iter())),
                    Some(Event::EndTableCell),
                ),
                None => continue,
            },
        };
        stack.push(todo);
        w.write_event(start);
        stack.extend(end.map(Todo::End));
        stack.extend(children);
    }
    w.finish()
}

/// The event that starts or is a node, its children, and the event that ends it.
type Parts<'a> = (Event<'a>, Option<Todo<'a>>, Option<Event<'static>>);

fn block(block: &Block) -> Parts<'_> {
    let with = |start, children, end| (start, Some(children), Some(end));
    match block {
        Block::Paragraph { inlines, .. } => with(
            Event::StartParagraph,
            Todo::Inlines(inlines.iter()),
            Event::EndParagraph,
        ),
        Block::Heading { level, inlines, .. } => with(
            Event::StartHeading { level: *level },
            Todo::Inlines(inlines.iter()),
            Event::EndHeading,
        ),
        Block::QuoteLine { inlines, .. } => with(
            Event::StartQuoteLine,
            Todo::Inlines(inlines.iter()),
            Event::EndQuoteLine,
        ),
        Block::Blockquote {
            params, children, ..
        } => with(
            Event::StartBlockquote {
                params: params.clone(),
            },
            Todo::Blocks(children.iter()),
            Event::EndBlockquote,
        ),
        Block::Panel {
            title,
            params,
            children,
            ..
        } => with(
            Event::StartPanel {
                title: title.clone(),
                params: params.clone(),
            },
            Todo::Blocks(children.iter()),
            Event::EndPanel,
        ),
        Block::List { marker, items, .. } => with(
            Event::StartList { marker: *marker },
            Todo::Items(items.iter()),
            Event::EndList,
        ),
        Block::Table { rows, .. } => {
            with(Event::StartTable, Todo::Rows(rows.iter()), Event::EndTable)
        }
        Block::CodeBlock {
            content,
            language,
            params,
            ..
        } => {
            let event = Event::CodeBlock {
                language: language.clone(),
                params: params.clone(),
                content: Cow::Borrowed(content),
            };
            (event, None, None)
        }
        Block::Noformat {
            content, params, ..
        } => {
            let event = Event::Noformat {
                params: params.clone(),
                content: Cow::Borrowed(content),
            };
            (event, None, None)
        }
        Block::HorizontalRule { .. } => (Event::HorizontalRule, None, None),
    }
}

fn inline(inline: &Inline) -> Parts<'_> {
    let leaf = |event| (event, None, None);
    let (start, children, end) = match inline {
        Inline::Text(s, _) => return leaf(Event::Text(Cow::Borrowed(s))),
        Inline::Code(s, _) => return leaf(Event::InlineCode(Cow::Borrowed(s))),
        Inline::Mention(s, _) => return leaf(Event::Mention(Cow::Borrowed(s))),
        Inline::Anchor(s, _) => return leaf(Event::Anchor(Cow::Borrowed(s))),
        Inline::Emoticon(s, _) => return leaf(Event::Emoticon(Cow::Borrowed(s))),
        Inline::Entity(s, _) => return leaf(Event::Entity(Cow::Borrowed(s))),
        Inline::Macro(s, _) => return leaf(Event::Macro(Cow::Borrowed(s))),
        Inline::LineBreak(_) => return leaf(Event::LineBreak),
        Inline::Newline(_) => return leaf(Event::Newline),
        Inline::EnDash(_) => return leaf(Event::EnDash),
        Inline::EmDash(_) => return leaf(Event::EmDash),
        Inline::Image {
            url, attributes, ..
        } => {
            return leaf(Event::InlineImage {
                url: Cow::Borrowed(url),
                attributes: attributes.clone(),
            });
        }
        Inline::Bold(c, _) => (Event::StartBold, c, Event::EndBold),
        Inline::Italic(c, _) => (Event::StartItalic, c, Event::EndItalic),
        Inline::Underline(c, _) => (Event::StartUnderline, c, Event::EndUnderline),
        Inline::Strikethrough(c, _) => (Event::StartStrikethrough, c, Event::EndStrikethrough),
        Inline::Superscript(c, _) => (Event::StartSuperscript, c, Event::EndSuperscript),
        Inline::Subscript(c, _) => (Event::StartSubscript, c, Event::EndSubscript),
        Inline::Citation(c, _) => (Event::StartCitation, c, Event::EndCitation),
        Inline::Link {
            url,
            title,
            form,
            children,
            ..
        } => {
            let start = Event::StartLink {
                url: Cow::Borrowed(url),
                title: title.as_deref().map(Cow::Borrowed),
                form: *form,
            };
            (start, children, Event::EndLink)
        }
        Inline::ColorSpan {
            color, children, ..
        } => {
            let start = Event::StartColorSpan {
                color: Cow::Borrowed(color),
            };
            (start, children, Event::EndColorSpan)
        }
    };
    (start, Some(Todo::Inlines(children.iter())), Some(end))
}
