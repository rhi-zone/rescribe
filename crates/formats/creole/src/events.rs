//! Event types, the pull parser [`EventIter`], and [`DocEvents`], which walks
//! an existing AST.

use std::borrow::Cow;

use crate::ast::*;

/// A streaming event from a Creole document.
///
/// `Start*`/`End*` pairs always balance.
#[derive(Debug, PartialEq, Clone)]
pub enum Event<'a> {
    // ── Block events ──────────────────────────────────────────────────────────
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
    },
    EndHeading,
    StartBlockquote {
        marker: QuoteMarker,
    },
    EndBlockquote,
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem,
    EndListItem,
    /// The block's content follows as `Text` events, one per line, each ending in
    /// `\n`.
    StartCodeBlock,
    EndCodeBlock,
    HorizontalRule,
    StartTable,
    EndTable,
    StartTableRow,
    EndTableRow,
    StartTableCell {
        is_header: bool,
    },
    EndTableCell,
    StartDefinitionList,
    EndDefinitionList,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc {
        same_line: bool,
    },
    EndDefinitionDesc,

    // ── Inline events ─────────────────────────────────────────────────────────
    Text(Cow<'a, str>),
    LineBreak,
    SoftBreak,
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartMonospace,
    EndMonospace,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartUnderline,
    EndUnderline,
    InlineCode(Cow<'a, str>),
    /// Followed directly by `EndLink` when the link has no description.
    StartLink {
        url: Cow<'a, str>,
        syntax: LinkSyntax,
    },
    EndLink,
    InlineImage {
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
    },
    Placeholder(Cow<'a, str>),
    Plugin(Cow<'a, str>),
}

/// An event that borrows nothing from the input.
pub type OwnedEvent = Event<'static>;

fn owned(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::Text(s) => Event::Text(owned(s)),
            Event::InlineCode(s) => Event::InlineCode(owned(s)),
            Event::Placeholder(s) => Event::Placeholder(owned(s)),
            Event::Plugin(s) => Event::Plugin(owned(s)),
            Event::StartCodeBlock => Event::StartCodeBlock,
            Event::EndCodeBlock => Event::EndCodeBlock,
            Event::StartLink { url, syntax } => Event::StartLink {
                url: owned(url),
                syntax,
            },
            Event::InlineImage { url, alt } => Event::InlineImage {
                url: owned(url),
                alt: alt.map(owned),
            },
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::StartBlockquote { marker } => Event::StartBlockquote { marker },
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartList { ordered } => Event::StartList { ordered },
            Event::EndList => Event::EndList,
            Event::StartListItem => Event::StartListItem,
            Event::EndListItem => Event::EndListItem,
            Event::HorizontalRule => Event::HorizontalRule,
            Event::StartTable => Event::StartTable,
            Event::EndTable => Event::EndTable,
            Event::StartTableRow => Event::StartTableRow,
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell { is_header } => Event::StartTableCell { is_header },
            Event::EndTableCell => Event::EndTableCell,
            Event::StartDefinitionList => Event::StartDefinitionList,
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm => Event::StartDefinitionTerm,
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc { same_line } => Event::StartDefinitionDesc { same_line },
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::LineBreak => Event::LineBreak,
            Event::SoftBreak => Event::SoftBreak,
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartMonospace => Event::StartMonospace,
            Event::EndMonospace => Event::EndMonospace,
            Event::StartSuperscript => Event::StartSuperscript,
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartSubscript => Event::StartSubscript,
            Event::EndSubscript => Event::EndSubscript,
            Event::StartUnderline => Event::StartUnderline,
            Event::EndUnderline => Event::EndUnderline,
            Event::EndLink => Event::EndLink,
        }
    }
}

// ── Parsing ──────────────────────────────────────────────────────────────────

#[cfg(feature = "reader-batch")]
pub(crate) use parsing::{EventSink, Push};
#[cfg(feature = "reader-streaming")]
pub use pull::{EventIter, events};

#[cfg(any(feature = "reader-batch", feature = "reader-streaming"))]
mod parsing {
    use super::Event;
    use crate::ast::{LinkSyntax, QuoteMarker, Span};
    use crate::machine::{Mark, Sink};
    use std::borrow::Cow;

    pub(crate) trait Push<'a> {
        fn push(&mut self, event: Event<'a>);
    }

    /// Reports what the machine recognizes as events.
    pub(crate) struct EventSink<P>(pub P);

    impl<'a, P: Push<'a>> Sink<'a> for EventSink<P> {
        fn start_paragraph(&mut self, _: usize) {
            self.0.push(Event::StartParagraph);
        }
        fn end_paragraph(&mut self, _: usize) {
            self.0.push(Event::EndParagraph);
        }
        fn heading(&mut self, level: u8, text: Option<(&'a str, Span)>, _: Span) {
            self.0.push(Event::StartHeading { level });
            if let Some((text, _)) = text {
                self.0.push(Event::Text(Cow::Borrowed(text)));
            }
            self.0.push(Event::EndHeading);
        }
        fn horizontal_rule(&mut self, _: Span) {
            self.0.push(Event::HorizontalRule);
        }
        fn start_blockquote(&mut self, marker: QuoteMarker, _: usize) {
            self.0.push(Event::StartBlockquote { marker });
        }
        fn end_blockquote(&mut self, _: usize) {
            self.0.push(Event::EndBlockquote);
        }
        fn start_list(&mut self, ordered: bool, _: usize) {
            self.0.push(Event::StartList { ordered });
        }
        fn end_list(&mut self, _: usize) {
            self.0.push(Event::EndList);
        }
        fn start_list_item(&mut self, _: usize) {
            self.0.push(Event::StartListItem);
        }
        fn end_list_item(&mut self, _: usize) {
            self.0.push(Event::EndListItem);
        }
        fn start_table(&mut self, _: usize) {
            self.0.push(Event::StartTable);
        }
        fn end_table(&mut self, _: usize) {
            self.0.push(Event::EndTable);
        }
        fn start_row(&mut self, _: usize) {
            self.0.push(Event::StartTableRow);
        }
        fn end_row(&mut self, _: usize) {
            self.0.push(Event::EndTableRow);
        }
        fn start_cell(&mut self, is_header: bool, _: usize) {
            self.0.push(Event::StartTableCell { is_header });
        }
        fn end_cell(&mut self, _: usize) {
            self.0.push(Event::EndTableCell);
        }
        fn start_definition_list(&mut self, _: usize) {
            self.0.push(Event::StartDefinitionList);
        }
        fn end_definition_list(&mut self, _: usize) {
            self.0.push(Event::EndDefinitionList);
        }
        fn start_term(&mut self, _: usize) {
            self.0.push(Event::StartDefinitionTerm);
        }
        fn end_term(&mut self, _: usize) {
            self.0.push(Event::EndDefinitionTerm);
        }
        fn start_desc(&mut self, same_line: bool, _: usize) {
            self.0.push(Event::StartDefinitionDesc { same_line });
        }
        fn end_desc(&mut self, _: usize) {
            self.0.push(Event::EndDefinitionDesc);
        }
        fn start_code_block(&mut self, _: usize) {
            self.0.push(Event::StartCodeBlock);
        }
        fn code_block_line(&mut self, line: Cow<'a, str>) {
            self.0.push(Event::Text(line));
        }
        fn end_code_block(&mut self, _: usize) {
            self.0.push(Event::EndCodeBlock);
        }
        fn text(&mut self, text: Cow<'a, str>, _: Span) {
            self.0.push(Event::Text(text));
        }
        fn start_mark(&mut self, mark: Mark, _: usize) {
            self.0.push(match mark {
                Mark::Bold => Event::StartBold,
                Mark::Italic => Event::StartItalic,
                Mark::Monospace => Event::StartMonospace,
                Mark::Superscript => Event::StartSuperscript,
                Mark::Subscript => Event::StartSubscript,
                Mark::Underline => Event::StartUnderline,
            });
        }
        fn end_mark(&mut self, mark: Mark, _: usize) {
            self.0.push(match mark {
                Mark::Bold => Event::EndBold,
                Mark::Italic => Event::EndItalic,
                Mark::Monospace => Event::EndMonospace,
                Mark::Superscript => Event::EndSuperscript,
                Mark::Subscript => Event::EndSubscript,
                Mark::Underline => Event::EndUnderline,
            });
        }
        fn code(&mut self, content: &'a str, _: Span) {
            self.0.push(Event::InlineCode(Cow::Borrowed(content)));
        }
        fn start_link(&mut self, url: &'a str, syntax: LinkSyntax, _: usize) {
            let url = Cow::Borrowed(url);
            self.0.push(Event::StartLink { url, syntax });
        }
        fn end_link(&mut self, _: usize) {
            self.0.push(Event::EndLink);
        }
        fn image(&mut self, url: &'a str, alt: Option<Cow<'a, str>>, _: Span) {
            let url = Cow::Borrowed(url);
            self.0.push(Event::InlineImage { url, alt });
        }
        fn line_break(&mut self, _: Span) {
            self.0.push(Event::LineBreak);
        }
        fn soft_break(&mut self, _: Span) {
            self.0.push(Event::SoftBreak);
        }
        fn placeholder(&mut self, content: &'a str, _: Span) {
            self.0.push(Event::Placeholder(Cow::Borrowed(content)));
        }
        fn plugin(&mut self, content: &'a str, _: Span) {
            self.0.push(Event::Plugin(Cow::Borrowed(content)));
        }
    }
}

#[cfg(feature = "reader-streaming")]
mod pull {
    use super::Event;
    use super::parsing::{EventSink, Push};
    use crate::machine::{Machine, Source, decode_lossy};
    use std::collections::VecDeque;

    /// Pull parser. Each `next()` parses at most as many input lines as it
    /// takes to produce an event.
    pub struct EventIter<'a> {
        /// `None` once the end of the input has been handled.
        rest: Option<&'a [u8]>,
        offset: usize,
        machine: Machine,
        queue: VecDeque<Event<'a>>,
    }

    /// Parse `input` as a stream of events.
    pub fn events(input: &str) -> EventIter<'_> {
        EventIter::new(input)
    }

    impl<'a> EventIter<'a> {
        pub fn new(input: &'a str) -> Self {
            Self::from_bytes(input.as_bytes())
        }

        /// Invalid UTF-8 sequences are read as U+FFFD.
        pub fn from_bytes(input: &'a [u8]) -> Self {
            EventIter {
                rest: Some(input),
                offset: 0,
                machine: Machine::default(),
                queue: VecDeque::new(),
            }
        }
    }

    impl<'a> Iterator for EventIter<'a> {
        type Item = Event<'a>;

        fn next(&mut self) -> Option<Event<'a>> {
            loop {
                if let Some(event) = self.queue.pop_front() {
                    return Some(event);
                }
                let rest = self.rest?;
                if rest.is_empty() {
                    self.rest = None;
                    self.machine
                        .finish(&mut EventSink(Borrowing(&mut self.queue)));
                    continue;
                }
                let len = rest
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(rest.len(), |n| n + 1);
                let (line, rest) = rest.split_at(len);
                match std::str::from_utf8(line) {
                    Ok(line) => self.machine.line(
                        &Source::new(line, self.offset),
                        &mut EventSink(Borrowing(&mut self.queue)),
                    ),
                    Err(_) => {
                        let (line, shifts) = decode_lossy(line);
                        self.machine.line(
                            &Source::shifted(&line, self.offset, &shifts),
                            &mut EventSink(Owning(&mut self.queue)),
                        );
                    }
                }
                self.offset += len;
                self.rest = Some(rest);
            }
        }
    }

    struct Borrowing<'q, 'a>(&'q mut VecDeque<Event<'a>>);

    impl<'a> Push<'a> for Borrowing<'_, 'a> {
        fn push(&mut self, event: Event<'a>) {
            self.0.push_back(event);
        }
    }

    /// For lines whose decoded text doesn't live in the input.
    struct Owning<'q, 'a>(&'q mut VecDeque<Event<'a>>);

    impl<'l> Push<'l> for Owning<'_, '_> {
        fn push(&mut self, event: Event<'l>) {
            self.0.push_back(event.into_owned());
        }
    }
}

// ── AST walk ─────────────────────────────────────────────────────────────────

/// The events of an existing AST, borrowing from it. Uses an explicit stack,
/// so depth is limited by memory only.
pub struct DocEvents<'a> {
    stack: Vec<Step<'a>>,
}

enum Step<'a> {
    Blocks(std::slice::Iter<'a, Block>),
    Items(std::slice::Iter<'a, ListItem>),
    Rows(std::slice::Iter<'a, TableRow>),
    Cells(std::slice::Iter<'a, TableCell>),
    Definitions(std::slice::Iter<'a, DefinitionItem>),
    Descs(std::slice::Iter<'a, DefinitionDesc>),
    Inlines(std::slice::Iter<'a, Inline>),
    CodeLines(std::str::SplitInclusive<'a, char>),
    End(OwnedEvent),
}

impl<'a> DocEvents<'a> {
    pub fn new(doc: &'a CreoleDoc) -> Self {
        DocEvents {
            stack: vec![Step::Blocks(doc.blocks.iter())],
        }
    }

    fn enter(&mut self, start: Event<'a>, content: Step<'a>, end: OwnedEvent) -> Event<'a> {
        self.stack.push(Step::End(end));
        self.stack.push(content);
        start
    }

    fn block(&mut self, block: &'a Block) -> Event<'a> {
        match block {
            Block::Paragraph { inlines, .. } => self.enter(
                Event::StartParagraph,
                Step::Inlines(inlines.iter()),
                Event::EndParagraph,
            ),
            Block::Heading { level, inlines, .. } => self.enter(
                Event::StartHeading { level: *level },
                Step::Inlines(inlines.iter()),
                Event::EndHeading,
            ),
            Block::CodeBlock { content, .. } => self.enter(
                Event::StartCodeBlock,
                Step::CodeLines(content.split_inclusive('\n')),
                Event::EndCodeBlock,
            ),
            Block::Blockquote {
                marker, children, ..
            } => self.enter(
                Event::StartBlockquote { marker: *marker },
                Step::Blocks(children.iter()),
                Event::EndBlockquote,
            ),
            Block::List { ordered, items, .. } => self.enter(
                Event::StartList { ordered: *ordered },
                Step::Items(items.iter()),
                Event::EndList,
            ),
            Block::Table { rows, .. } => {
                self.enter(Event::StartTable, Step::Rows(rows.iter()), Event::EndTable)
            }
            Block::DefinitionList { items, .. } => self.enter(
                Event::StartDefinitionList,
                Step::Definitions(items.iter()),
                Event::EndDefinitionList,
            ),
            Block::HorizontalRule(_) => Event::HorizontalRule,
        }
    }

    fn inline(&mut self, inline: &'a Inline) -> Event<'a> {
        match inline {
            Inline::Text(s, _) => Event::Text(Cow::Borrowed(s)),
            Inline::Code(s, _) => Event::InlineCode(Cow::Borrowed(s)),
            Inline::Placeholder(s, _) => Event::Placeholder(Cow::Borrowed(s)),
            Inline::Plugin(s, _) => Event::Plugin(Cow::Borrowed(s)),
            Inline::LineBreak(_) => Event::LineBreak,
            Inline::SoftBreak(_) => Event::SoftBreak,
            Inline::Image { url, alt, .. } => Event::InlineImage {
                url: Cow::Borrowed(url),
                alt: alt.as_deref().map(Cow::Borrowed),
            },
            Inline::Bold(children, _) => self.enter(
                Event::StartBold,
                Step::Inlines(children.iter()),
                Event::EndBold,
            ),
            Inline::Italic(children, _) => self.enter(
                Event::StartItalic,
                Step::Inlines(children.iter()),
                Event::EndItalic,
            ),
            Inline::Monospace(children, _) => self.enter(
                Event::StartMonospace,
                Step::Inlines(children.iter()),
                Event::EndMonospace,
            ),
            Inline::Superscript(children, _) => self.enter(
                Event::StartSuperscript,
                Step::Inlines(children.iter()),
                Event::EndSuperscript,
            ),
            Inline::Subscript(children, _) => self.enter(
                Event::StartSubscript,
                Step::Inlines(children.iter()),
                Event::EndSubscript,
            ),
            Inline::Underline(children, _) => self.enter(
                Event::StartUnderline,
                Step::Inlines(children.iter()),
                Event::EndUnderline,
            ),
            Inline::Link {
                url,
                children,
                syntax,
                ..
            } => self.enter(
                Event::StartLink {
                    url: Cow::Borrowed(url),
                    syntax: *syntax,
                },
                Step::Inlines(children.iter()),
                Event::EndLink,
            ),
        }
    }
}

impl<'a> Iterator for DocEvents<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            let event = match self.stack.last_mut()? {
                Step::Blocks(it) => it.next().map(|b| self.block(b)),
                Step::CodeLines(it) => it.next().map(|line| Event::Text(Cow::Borrowed(line))),
                Step::Inlines(it) => it.next().map(|i| self.inline(i)),
                Step::Items(it) => it.next().map(|item| {
                    self.enter(
                        Event::StartListItem,
                        Step::Blocks(item.blocks.iter()),
                        Event::EndListItem,
                    )
                }),
                Step::Rows(it) => it.next().map(|row| {
                    self.enter(
                        Event::StartTableRow,
                        Step::Cells(row.cells.iter()),
                        Event::EndTableRow,
                    )
                }),
                Step::Cells(it) => it.next().map(|cell| {
                    self.enter(
                        Event::StartTableCell {
                            is_header: cell.is_header,
                        },
                        Step::Inlines(cell.inlines.iter()),
                        Event::EndTableCell,
                    )
                }),
                Step::Definitions(it) => it.next().map(|item| {
                    self.stack.push(Step::Descs(item.descs.iter()));
                    self.enter(
                        Event::StartDefinitionTerm,
                        Step::Inlines(item.term.inlines.iter()),
                        Event::EndDefinitionTerm,
                    )
                }),
                Step::Descs(it) => it.next().map(|desc| {
                    self.enter(
                        Event::StartDefinitionDesc {
                            same_line: desc.same_line,
                        },
                        Step::Inlines(desc.inlines.iter()),
                        Event::EndDefinitionDesc,
                    )
                }),
                Step::End(_) => {
                    let Some(Step::End(event)) = self.stack.pop() else {
                        unreachable!()
                    };
                    return Some(event);
                }
            };
            if event.is_some() {
                return event;
            }
            self.stack.pop();
        }
    }
}
