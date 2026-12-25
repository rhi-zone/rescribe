//! Events, and the pull iterator over them.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::*;
use crate::batch::Feeder;
use crate::block::{self, Machine, Window};
use crate::inline::Phrase;
use crate::sink::{Construct, Sink};

/// An event of a Jira document. `Start*`/`End*` pairs nest properly. Paragraphs, headings and
/// quote lines contain inline events; items, cells, quotes and panels contain block events.
///
/// The variants mirror [`Block`] and [`Inline`]; see those for what each stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
    },
    EndHeading,
    StartQuoteLine,
    EndQuoteLine,
    StartBlockquote {
        params: Vec<Param>,
    },
    EndBlockquote,
    StartPanel {
        title: Option<String>,
        params: Vec<Param>,
    },
    EndPanel,
    StartList {
        marker: ListMarker,
    },
    EndList,
    StartListItem,
    EndListItem,
    CodeBlock {
        language: Option<String>,
        params: Vec<Param>,
        content: Cow<'a, str>,
    },
    Noformat {
        params: Vec<Param>,
        content: Cow<'a, str>,
    },
    HorizontalRule,
    StartTable,
    EndTable,
    StartTableRow,
    EndTableRow,
    StartTableCell {
        is_header: bool,
    },
    EndTableCell,

    Text(Cow<'a, str>),
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline,
    EndUnderline,
    StartStrikethrough,
    EndStrikethrough,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartCitation,
    EndCitation,
    InlineCode(Cow<'a, str>),
    StartLink {
        url: Cow<'a, str>,
        title: Option<Cow<'a, str>>,
        form: LinkForm,
    },
    EndLink,
    StartColorSpan {
        color: Cow<'a, str>,
    },
    EndColorSpan,
    InlineImage {
        url: Cow<'a, str>,
        attributes: Vec<Param>,
    },
    Mention(Cow<'a, str>),
    Anchor(Cow<'a, str>),
    LineBreak,
    Newline,
    EnDash,
    EmDash,
    Emoticon(Cow<'a, str>),
    Entity(Cow<'a, str>),
    Macro(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

fn own(c: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(c.into_owned())
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::StartQuoteLine => Event::StartQuoteLine,
            Event::EndQuoteLine => Event::EndQuoteLine,
            Event::StartBlockquote { params } => Event::StartBlockquote { params },
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartPanel { title, params } => Event::StartPanel { title, params },
            Event::EndPanel => Event::EndPanel,
            Event::StartList { marker } => Event::StartList { marker },
            Event::EndList => Event::EndList,
            Event::StartListItem => Event::StartListItem,
            Event::EndListItem => Event::EndListItem,
            Event::CodeBlock {
                language,
                params,
                content,
            } => Event::CodeBlock {
                language,
                params,
                content: own(content),
            },
            Event::Noformat { params, content } => Event::Noformat {
                params,
                content: own(content),
            },
            Event::HorizontalRule => Event::HorizontalRule,
            Event::StartTable => Event::StartTable,
            Event::EndTable => Event::EndTable,
            Event::StartTableRow => Event::StartTableRow,
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell { is_header } => Event::StartTableCell { is_header },
            Event::EndTableCell => Event::EndTableCell,
            Event::Text(s) => Event::Text(own(s)),
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartUnderline => Event::StartUnderline,
            Event::EndUnderline => Event::EndUnderline,
            Event::StartStrikethrough => Event::StartStrikethrough,
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartSuperscript => Event::StartSuperscript,
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartSubscript => Event::StartSubscript,
            Event::EndSubscript => Event::EndSubscript,
            Event::StartCitation => Event::StartCitation,
            Event::EndCitation => Event::EndCitation,
            Event::InlineCode(s) => Event::InlineCode(own(s)),
            Event::StartLink { url, title, form } => Event::StartLink {
                url: own(url),
                title: title.map(own),
                form,
            },
            Event::EndLink => Event::EndLink,
            Event::StartColorSpan { color } => Event::StartColorSpan { color: own(color) },
            Event::EndColorSpan => Event::EndColorSpan,
            Event::InlineImage { url, attributes } => Event::InlineImage {
                url: own(url),
                attributes,
            },
            Event::Mention(s) => Event::Mention(own(s)),
            Event::Anchor(s) => Event::Anchor(own(s)),
            Event::LineBreak => Event::LineBreak,
            Event::Newline => Event::Newline,
            Event::EnDash => Event::EnDash,
            Event::EmDash => Event::EmDash,
            Event::Emoticon(s) => Event::Emoticon(own(s)),
            Event::Entity(s) => Event::Entity(own(s)),
            Event::Macro(s) => Event::Macro(own(s)),
        }
    }
}

/// Receives events with their spans. That of an `End*` event covers the whole construct; that of
/// a `Start*` event is empty, since the end isn't known yet.
pub(crate) trait EventSink<'s> {
    fn event(&mut self, event: Event<'s>, span: Span);
}

/// Turns what the parser reports into events.
pub(crate) struct ToEvents<S>(pub S);

impl<'s, S: EventSink<'s>> ToEvents<S> {
    fn start(&mut self, event: Event<'s>, at: usize) {
        self.0.event(event, Span::new(at, at));
    }
}

impl<'s, S: EventSink<'s>> Sink<'s> for ToEvents<S> {
    fn start_paragraph(&mut self, at: usize) {
        self.start(Event::StartParagraph, at);
    }

    fn start_heading(&mut self, level: u8, at: usize) {
        self.start(Event::StartHeading { level }, at);
    }

    fn start_quote_line(&mut self, at: usize) {
        self.start(Event::StartQuoteLine, at);
    }

    fn start_quote(&mut self, params: Vec<Param>, at: usize) {
        self.start(Event::StartBlockquote { params }, at);
    }

    fn start_panel(&mut self, title: Option<String>, params: Vec<Param>, at: usize) {
        self.start(Event::StartPanel { title, params }, at);
    }

    fn start_list(&mut self, marker: ListMarker, at: usize) {
        self.start(Event::StartList { marker }, at);
    }

    fn start_item(&mut self, at: usize) {
        self.start(Event::StartListItem, at);
    }

    fn start_table(&mut self, at: usize) {
        self.start(Event::StartTable, at);
    }

    fn start_row(&mut self, at: usize) {
        self.start(Event::StartTableRow, at);
    }

    fn start_cell(&mut self, is_header: bool, at: usize) {
        self.start(Event::StartTableCell { is_header }, at);
    }

    fn start_phrase(&mut self, phrase: Phrase, at: usize) {
        let event = match phrase {
            Phrase::Bold => Event::StartBold,
            Phrase::Italic => Event::StartItalic,
            Phrase::Underline => Event::StartUnderline,
            Phrase::Strikethrough => Event::StartStrikethrough,
            Phrase::Superscript => Event::StartSuperscript,
            Phrase::Subscript => Event::StartSubscript,
            Phrase::Citation => Event::StartCitation,
        };
        self.start(event, at);
    }

    fn start_link(
        &mut self,
        url: Cow<'s, str>,
        title: Option<Cow<'s, str>>,
        form: LinkForm,
        at: usize,
    ) {
        self.start(Event::StartLink { url, title, form }, at);
    }

    fn start_color(&mut self, color: Cow<'s, str>, at: usize) {
        self.start(Event::StartColorSpan { color }, at);
    }

    fn end(&mut self, construct: Construct, span: Span) {
        let event = match construct {
            Construct::Paragraph => Event::EndParagraph,
            Construct::Heading => Event::EndHeading,
            Construct::QuoteLine => Event::EndQuoteLine,
            Construct::Quote => Event::EndBlockquote,
            Construct::Panel => Event::EndPanel,
            Construct::List => Event::EndList,
            Construct::Item => Event::EndListItem,
            Construct::Table => Event::EndTable,
            Construct::Row => Event::EndTableRow,
            Construct::Cell => Event::EndTableCell,
            Construct::Phrase(Phrase::Bold) => Event::EndBold,
            Construct::Phrase(Phrase::Italic) => Event::EndItalic,
            Construct::Phrase(Phrase::Underline) => Event::EndUnderline,
            Construct::Phrase(Phrase::Strikethrough) => Event::EndStrikethrough,
            Construct::Phrase(Phrase::Superscript) => Event::EndSuperscript,
            Construct::Phrase(Phrase::Subscript) => Event::EndSubscript,
            Construct::Phrase(Phrase::Citation) => Event::EndCitation,
            Construct::Link => Event::EndLink,
            Construct::Color => Event::EndColorSpan,
        };
        self.0.event(event, span);
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        params: Vec<Param>,
        content: &'s str,
        span: Span,
    ) {
        let event = Event::CodeBlock {
            language,
            params,
            content: Cow::Borrowed(content),
        };
        self.0.event(event, span);
    }

    fn noformat(&mut self, params: Vec<Param>, content: &'s str, span: Span) {
        let content = Cow::Borrowed(content);
        self.0.event(Event::Noformat { params, content }, span);
    }

    fn rule(&mut self, span: Span) {
        self.0.event(Event::HorizontalRule, span);
    }

    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        self.0.event(Event::Text(text), span);
    }

    fn code(&mut self, content: Cow<'s, str>, span: Span) {
        self.0.event(Event::InlineCode(content), span);
    }

    fn image(&mut self, url: Cow<'s, str>, attributes: Vec<Param>, span: Span) {
        self.0.event(Event::InlineImage { url, attributes }, span);
    }

    fn mention(&mut self, name: Cow<'s, str>, span: Span) {
        self.0.event(Event::Mention(name), span);
    }

    fn anchor(&mut self, name: Cow<'s, str>, span: Span) {
        self.0.event(Event::Anchor(name), span);
    }

    fn line_break(&mut self, span: Span) {
        self.0.event(Event::LineBreak, span);
    }

    fn newline(&mut self, span: Span) {
        self.0.event(Event::Newline, span);
    }

    fn en_dash(&mut self, span: Span) {
        self.0.event(Event::EnDash, span);
    }

    fn em_dash(&mut self, span: Span) {
        self.0.event(Event::EmDash, span);
    }

    fn emoticon(&mut self, source: &'s str, span: Span) {
        self.0.event(Event::Emoticon(Cow::Borrowed(source)), span);
    }

    fn entity(&mut self, source: &'s str, span: Span) {
        self.0.event(Event::Entity(Cow::Borrowed(source)), span);
    }

    fn raw_macro(&mut self, source: &'s str, span: Span) {
        self.0.event(Event::Macro(Cow::Borrowed(source)), span);
    }

    /// Only a tree is returned together with diagnostics.
    fn diagnostic(&mut self, _: Diagnostic) {}
}

struct Queue<'q, 'a>(&'q mut VecDeque<(Event<'a>, Span)>);

impl<'a> EventSink<'a> for Queue<'_, 'a> {
    fn event(&mut self, event: Event<'a>, span: Span) {
        self.0.push_back((event, span));
    }
}

struct OwningQueue<'q, 'a>(&'q mut VecDeque<(Event<'a>, Span)>);

impl<'s> EventSink<'s> for OwningQueue<'_, '_> {
    fn event(&mut self, event: Event<'s>, span: Span) {
        self.0.push_back((event.into_owned(), span));
    }
}

/// Pull parser: `next()` reads as many lines as it takes to complete a construct.
pub struct EventIter<'a> {
    source: Source<'a>,
    ready: VecDeque<(Event<'a>, Span)>,
}

enum Source<'a> {
    Str {
        input: &'a str,
        pos: usize,
        machine: Machine,
    },
    /// Input with invalid UTF-8, which has to be decoded piecewise.
    Bytes {
        input: &'a [u8],
        feeder: Feeder,
    },
    Done,
}

const DECODE_CHUNK: usize = 8 * 1024;

impl<'a> EventIter<'a> {
    pub(crate) fn from_bytes(input: &'a [u8]) -> Self {
        match std::str::from_utf8(input) {
            Ok(s) => events_str(s),
            Err(_) => EventIter {
                source: Source::Bytes {
                    input,
                    feeder: Feeder::default(),
                },
                ready: VecDeque::new(),
            },
        }
    }

    /// Like `next()`, with the event's byte range in the input. The range of an `End*` event
    /// covers the whole construct; that of a `Start*` event is empty, at the construct's start.
    pub fn next_with_span(&mut self) -> Option<(Event<'a>, Span)> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                return Some(item);
            }
            match &mut self.source {
                Source::Done => return None,
                Source::Str {
                    input,
                    pos,
                    machine,
                } => {
                    let window = Window::new(input, 0);
                    let mut sink = ToEvents(Queue(&mut self.ready));
                    if *pos < input.len() {
                        let (end, next) = block::line_end(input, *pos);
                        machine.line(window, *pos, end, &mut sink);
                        *pos = next;
                    } else {
                        machine.finish(window, &mut sink);
                        self.source = Source::Done;
                    }
                }
                Source::Bytes { input, feeder } => {
                    let mut sink = ToEvents(OwningQueue(&mut self.ready));
                    if input.is_empty() {
                        feeder.finish(&mut sink);
                        self.source = Source::Done;
                    } else {
                        let (chunk, rest) = input.split_at(input.len().min(DECODE_CHUNK));
                        *input = rest;
                        feeder.feed(chunk, &mut sink);
                    }
                }
            }
        }
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        self.next_with_span().map(|(event, _)| event)
    }
}

/// Iterate over the events of `input`.
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter {
        source: Source::Str {
            input,
            pos: 0,
            machine: Machine::default(),
        },
        ready: VecDeque::new(),
    }
}
