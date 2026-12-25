//! RTF as a sequence of document events.
//!
//! [`SemanticEventIter`] runs the parser as far as the next finished paragraph
//! or table row and gives out its events. A paragraph cannot be announced
//! earlier: its properties are those in force at the `\par` that ends it.

use crate::ast::{Align, Block, Color, Diagnostic, Font, Inline, Span, TableRow, UnderlineKind};
use crate::build::Sink;
use crate::format::Format;
use crate::lex::next_token;
use crate::machine::Machine;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;

/// A piece of a document. The events of a document are its tree in depth-first
/// order; see [`Block`] and [`Inline`] for what each construct and its fields
/// mean.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    /// Always the first event.
    StartDocument {
        /// The font table as declared in the header.
        fonts: Vec<Font>,
        /// The color table as declared in the header.
        colors: Vec<Color>,
        /// See [`RtfDoc::prolog`](crate::RtfDoc::prolog).
        prolog: String,
    },
    /// Always the last event.
    EndDocument,

    StartParagraph {
        align: Align,
        para_props: Cow<'a, str>,
    },
    EndParagraph,
    StartHeading {
        level: u8,
        align: Align,
        para_props: Cow<'a, str>,
    },
    EndHeading,
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem,
    EndListItem,
    StartTable,
    EndTable,
    StartTableRow {
        props: Cow<'a, str>,
    },
    EndTableRow,
    StartTableCell,
    EndTableCell,
    /// [`Block::Raw`]
    RawBlock(Cow<'a, str>),

    Text(Cow<'a, str>),
    LineBreak,
    /// [`Inline::Raw`]
    RawInline(Cow<'a, str>),
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline {
        kind: UnderlineKind,
    },
    EndUnderline,
    StartStrikethrough {
        double: bool,
    },
    EndStrikethrough,
    StartLink {
        url: String,
        field: String,
    },
    EndLink,
    StartField {
        field: String,
    },
    EndField,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartFontSize {
        size: u16,
    },
    EndFontSize,
    StartColor {
        r: u8,
        g: u8,
        b: u8,
    },
    EndColor,
    StartAllCaps,
    EndAllCaps,
    StartSmallCaps,
    EndSmallCaps,
    StartHidden,
    EndHidden,
    StartCharSpan {
        char_props: String,
    },
    EndCharSpan,
    StartFont {
        name: String,
    },
    EndFont,
    StartBgColor {
        r: u8,
        g: u8,
        b: u8,
    },
    EndBgColor,
    StartLang {
        lcid: u16,
    },
    EndLang,
    /// The events of the note's paragraphs follow.
    StartFootnote {
        endnote: bool,
    },
    EndFootnote,
    /// The events of the paragraphs in the shape follow.
    StartShape {
        x: i64,
        y: i64,
        width: i64,
        height: i64,
        z_order: i64,
        shape_props: String,
        named_props: Vec<(String, String)>,
        fallback_raw: String,
    },
    EndShape,
}

/// An [`Event`] that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    /// The character property this event starts, if it starts one.
    pub(crate) fn start_format(&self) -> Option<Format> {
        Some(match self {
            Event::StartBold => Format::Bold,
            Event::StartItalic => Format::Italic,
            Event::StartUnderline { kind } => Format::Underline(*kind),
            Event::StartStrikethrough { double } => Format::Strikethrough { double: *double },
            Event::StartSuperscript => Format::Superscript,
            Event::StartSubscript => Format::Subscript,
            Event::StartFontSize { size } => Format::FontSize(*size),
            Event::StartColor { r, g, b } => Format::Color(*r, *g, *b),
            Event::StartAllCaps => Format::AllCaps,
            Event::StartSmallCaps => Format::SmallCaps,
            Event::StartHidden => Format::Hidden,
            Event::StartCharSpan { char_props } => Format::CharSpan(Arc::from(char_props.as_str())),
            Event::StartFont { name } => Format::Font(Arc::from(name.as_str())),
            Event::StartBgColor { r, g, b } => Format::BgColor(*r, *g, *b),
            Event::StartLang { lcid } => Format::Lang(*lcid),
            _ => return None,
        })
    }
}

/// Events waiting to be taken: at most those of one paragraph or table row.
#[derive(Default)]
pub(crate) struct EventQueue {
    /// Each with the source of its text, if it is `Text`.
    events: VecDeque<(OwnedEvent, Span)>,
}

impl EventQueue {
    pub(crate) fn pop(&mut self) -> Option<OwnedEvent> {
        self.events.pop_front().map(|(event, _)| event)
    }

    /// Like [`pop`](Self::pop), with text that stands in `input` as it is
    /// borrowed from there.
    fn pop_from<'a>(&mut self, input: &'a [u8]) -> Option<Event<'a>> {
        let (event, span) = self.events.pop_front()?;
        if let Event::Text(text) = &event
            && let Some(source) = input.get(span.start..span.end)
            && source == text.as_bytes()
            && let Ok(source) = std::str::from_utf8(source)
        {
            return Some(Event::Text(source.into()));
        }
        Some(event)
    }

    fn push(&mut self, event: OwnedEvent) {
        self.events.push_back((event, Span::NONE));
    }

    fn blocks(&mut self, blocks: Vec<Block>) {
        for block in blocks {
            self.push_block(block);
        }
    }

    fn push_block(&mut self, block: Block) {
        match block {
            Block::Paragraph {
                inlines,
                align,
                para_props,
                ..
            } => {
                let para_props = para_props.into();
                self.push(Event::StartParagraph { align, para_props });
                self.inlines(inlines);
                self.push(Event::EndParagraph);
            }
            Block::Heading {
                level,
                inlines,
                align,
                para_props,
                ..
            } => {
                self.push(Event::StartHeading {
                    level,
                    align,
                    para_props: para_props.into(),
                });
                self.inlines(inlines);
                self.push(Event::EndHeading);
            }
            Block::List { ordered, items, .. } => {
                self.push(Event::StartList { ordered });
                for item in items {
                    self.push(Event::StartListItem);
                    self.blocks(item);
                    self.push(Event::EndListItem);
                }
                self.push(Event::EndList);
            }
            Block::Table { rows, .. } => {
                self.push(Event::StartTable);
                for row in rows {
                    self.row(row);
                }
                self.push(Event::EndTable);
            }
            Block::Raw { rtf, .. } => self.push(Event::RawBlock(rtf.into())),
        }
    }

    fn inlines(&mut self, inlines: Vec<Inline>) {
        for inline in inlines {
            self.inline(inline);
        }
    }

    fn inline(&mut self, inline: Inline) {
        let (start, children, end) = match inline {
            Inline::Text { text, span } => {
                self.events.push_back((Event::Text(text.into()), span));
                return;
            }
            Inline::LineBreak { .. } => return self.push(Event::LineBreak),
            Inline::Raw { rtf, .. } => return self.push(Event::RawInline(rtf.into())),
            Inline::Footnote {
                endnote, content, ..
            } => {
                self.push(Event::StartFootnote { endnote });
                self.blocks(content);
                return self.push(Event::EndFootnote);
            }
            Inline::Shape {
                x,
                y,
                width,
                height,
                z_order,
                shape_props,
                named_props,
                text,
                fallback_raw,
                ..
            } => {
                self.push(Event::StartShape {
                    x,
                    y,
                    width,
                    height,
                    z_order,
                    shape_props,
                    named_props,
                    fallback_raw,
                });
                self.blocks(text);
                return self.push(Event::EndShape);
            }
            Inline::Link {
                url,
                field,
                children,
                ..
            } => (Event::StartLink { url, field }, children, Event::EndLink),
            Inline::Field {
                field, children, ..
            } => (Event::StartField { field }, children, Event::EndField),
            Inline::Bold { children, .. } => (Event::StartBold, children, Event::EndBold),
            Inline::Italic { children, .. } => (Event::StartItalic, children, Event::EndItalic),
            Inline::Underline { kind, children, .. } => (
                Event::StartUnderline { kind },
                children,
                Event::EndUnderline,
            ),
            Inline::Strikethrough {
                double, children, ..
            } => (
                Event::StartStrikethrough { double },
                children,
                Event::EndStrikethrough,
            ),
            Inline::Superscript { children, .. } => {
                (Event::StartSuperscript, children, Event::EndSuperscript)
            }
            Inline::Subscript { children, .. } => {
                (Event::StartSubscript, children, Event::EndSubscript)
            }
            Inline::FontSize { size, children, .. } => {
                (Event::StartFontSize { size }, children, Event::EndFontSize)
            }
            Inline::Color {
                r, g, b, children, ..
            } => (Event::StartColor { r, g, b }, children, Event::EndColor),
            Inline::AllCaps { children, .. } => (Event::StartAllCaps, children, Event::EndAllCaps),
            Inline::SmallCaps { children, .. } => {
                (Event::StartSmallCaps, children, Event::EndSmallCaps)
            }
            Inline::Hidden { children, .. } => (Event::StartHidden, children, Event::EndHidden),
            Inline::CharSpan {
                char_props,
                children,
                ..
            } => (
                Event::StartCharSpan { char_props },
                children,
                Event::EndCharSpan,
            ),
            Inline::Font { name, children, .. } => {
                (Event::StartFont { name }, children, Event::EndFont)
            }
            Inline::BgColor {
                r, g, b, children, ..
            } => (Event::StartBgColor { r, g, b }, children, Event::EndBgColor),
            Inline::Lang { lcid, children, .. } => {
                (Event::StartLang { lcid }, children, Event::EndLang)
            }
        };
        self.push(start);
        self.inlines(children);
        self.push(end);
    }
}

impl Sink for EventQueue {
    fn start(&mut self, fonts: Vec<Font>, colors: Vec<Color>, prolog: String) {
        self.push(Event::StartDocument {
            fonts,
            colors,
            prolog,
        });
    }

    fn start_list(&mut self, ordered: bool, _: usize) {
        self.push(Event::StartList { ordered });
    }

    fn start_item(&mut self) {
        self.push(Event::StartListItem);
    }

    fn end_item(&mut self) {
        self.push(Event::EndListItem);
    }

    fn end_list(&mut self, _: usize) {
        self.push(Event::EndList);
    }

    fn start_table(&mut self, _: usize) {
        self.push(Event::StartTable);
    }

    fn row(&mut self, row: TableRow) {
        self.push(Event::StartTableRow {
            props: row.props.into(),
        });
        for cell in row.cells {
            self.push(Event::StartTableCell);
            self.blocks(cell.blocks);
            self.push(Event::EndTableCell);
        }
        self.push(Event::EndTableRow);
    }

    fn end_table(&mut self, _: usize) {
        self.push(Event::EndTable);
    }

    fn block(&mut self, block: Block) {
        self.push_block(block);
    }

    fn end(&mut self) {
        self.push(Event::EndDocument);
    }
}

/// Iterator over the [`Event`]s of a document.
/// Text that needed no decoding is borrowed from the input.
pub struct SemanticEventIter<'a> {
    input: &'a [u8],
    pos: usize,
    machine: Machine<EventQueue>,
    finished: bool,
}

impl<'a> SemanticEventIter<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        SemanticEventIter {
            input,
            pos: 0,
            machine: Machine::new(EventQueue::default()),
            finished: false,
        }
    }

    /// Problems found in the part of the input read so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.machine.diagnostics()
    }
}

impl<'a> Iterator for SemanticEventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.machine.sink.pop_from(self.input) {
                return Some(event);
            }
            if self.finished {
                return None;
            }
            match next_token(self.input, self.pos, true) {
                Some((token, end)) => {
                    self.machine
                        .step(token, &self.input[self.pos..end], self.pos);
                    self.pos = end;
                }
                None => {
                    self.machine.finish(self.input.len());
                    self.finished = true;
                }
            }
        }
    }
}

/// `RtfDoc::events` for a string; see [`parse_str`](crate::parse_str).
pub fn events_str(input: &str) -> SemanticEventIter<'_> {
    SemanticEventIter::new(input.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{SAMPLES, parse};

    /// The events a tree stands for.
    #[test]
    fn events_match_the_tree() {
        for input in SAMPLES {
            let (doc, diagnostics) = parse(input.as_bytes());
            let mut queue = EventQueue::default();
            queue.start(doc.font_table, doc.color_table, doc.prolog);
            queue.blocks(doc.blocks);
            queue.end();
            let mut iter = events_str(input);
            let events: Vec<_> = iter.by_ref().collect();
            let expected: Vec<_> = std::iter::from_fn(|| queue.pop()).collect();
            assert_eq!(events, expected, "{input}");
            assert_eq!(iter.diagnostics(), diagnostics);
        }
    }

    #[test]
    fn text_is_borrowed_unless_decoded() {
        let events = events_str(r"{\rtf1 plain {\b bold} \'e9 x\par}");
        let borrowed: Vec<_> = events
            .filter_map(|e| match e {
                Event::Text(text) => Some((text.to_string(), matches!(text, Cow::Borrowed(_)))),
                _ => None,
            })
            .collect();
        let expected = [("plain ", true), ("bold", true), (" é x", false)];
        assert_eq!(borrowed, expected.map(|(text, b)| (text.to_string(), b)));
    }

    #[test]
    fn first_event_comes_after_the_header() {
        let input = r"{\rtf1\ansi x\par".to_string() + &"y\\par ".repeat(1000);
        let mut events = events_str(&input);
        assert!(matches!(events.next(), Some(Event::StartDocument { .. })));
        assert!(events.pos < 20);
    }
}
