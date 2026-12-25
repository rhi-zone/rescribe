//! Events and the pull iterator over them.
//!
//! Every event corresponds to an AST node of the same name; see
//! [`Block`](crate::Block) and [`Inline`](crate::Inline) for what the fields
//! mean. Events carry no spans, and problems in the input aren't reported:
//! for those, use [`crate::parse`] or [`crate::BatchParser`].

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::ast::Span;
use crate::ast::{AlignKind, Tag};
#[cfg(feature = "reader-streaming")]
use crate::machine::{Machine, Step};
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::machine::{Node, Sink};
#[cfg(feature = "reader-streaming")]
use crate::syntax::Window;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::syntax::{BlockKind, FormatKind, UriKind, VerbatimKind};

/// A streaming event from a BBCode document.
///
/// Text borrows from the input unless invalid UTF-8 had to be replaced.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    // ── Nodes with children ───────────────────────────────────────────────────
    StartParagraph,
    EndParagraph,
    StartBlockquote {
        tag: Tag,
    },
    EndBlockquote,
    StartList {
        tag: Tag,
    },
    EndList,
    StartListItem {
        tag: Tag,
    },
    EndListItem,
    StartTable {
        tag: Tag,
    },
    EndTable,
    StartTableRow {
        tag: Tag,
    },
    EndTableRow,
    StartTableCell {
        is_header: bool,
        tag: Tag,
    },
    EndTableCell,
    StartHeading {
        level: u8,
        tag: Tag,
    },
    EndHeading,
    StartAlignment {
        kind: AlignKind,
        tag: Tag,
    },
    EndAlignment,
    StartSpoiler {
        tag: Tag,
    },
    EndSpoiler,
    StartIndent {
        tag: Tag,
    },
    EndIndent,
    StartBold {
        tag: Tag,
    },
    EndBold,
    StartItalic {
        tag: Tag,
    },
    EndItalic,
    StartUnderline {
        tag: Tag,
    },
    EndUnderline,
    StartStrikethrough {
        tag: Tag,
    },
    EndStrikethrough,
    StartSubscript {
        tag: Tag,
    },
    EndSubscript,
    StartSuperscript {
        tag: Tag,
    },
    EndSuperscript,
    StartLink {
        tag: Tag,
    },
    EndLink,
    StartEmail {
        tag: Tag,
    },
    EndEmail,
    StartColor {
        tag: Tag,
    },
    EndColor,
    StartSize {
        tag: Tag,
    },
    EndSize,
    StartFont {
        tag: Tag,
    },
    EndFont,
    StartSpan {
        name: Cow<'static, str>,
        tag: Tag,
    },
    EndSpan,

    // ── Blocks without children ───────────────────────────────────────────────
    BlankLines {
        count: usize,
    },
    CodeBlock {
        tag: Tag,
        content: Cow<'a, str>,
    },
    Preformatted {
        tag: Tag,
        content: Cow<'a, str>,
    },
    HorizontalRule {
        tag: Tag,
        has_end_tag: bool,
    },

    // ── Inlines without children ──────────────────────────────────────────────
    Text(Cow<'a, str>),
    LineBreak,
    BareLink {
        tag: Tag,
        url: Cow<'a, str>,
    },
    BareEmail {
        tag: Tag,
        addr: Cow<'a, str>,
    },
    InlineCode {
        tag: Tag,
        content: Cow<'a, str>,
    },
    Noparse {
        tag: Tag,
        content: Cow<'a, str>,
    },
    InlineImage {
        tag: Tag,
        url: Option<Cow<'a, str>>,
    },
    Media {
        name: Cow<'static, str>,
        tag: Tag,
        content: Cow<'a, str>,
    },
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    /// Convert to an owned event (all `Cow::Borrowed` text fields become `Cow::Owned`).
    pub fn into_owned(self) -> OwnedEvent {
        fn own(text: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(text.into_owned())
        }
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartBlockquote { tag } => Event::StartBlockquote { tag },
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartList { tag } => Event::StartList { tag },
            Event::EndList => Event::EndList,
            Event::StartListItem { tag } => Event::StartListItem { tag },
            Event::EndListItem => Event::EndListItem,
            Event::StartTable { tag } => Event::StartTable { tag },
            Event::EndTable => Event::EndTable,
            Event::StartTableRow { tag } => Event::StartTableRow { tag },
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell { is_header, tag } => Event::StartTableCell { is_header, tag },
            Event::EndTableCell => Event::EndTableCell,
            Event::StartHeading { level, tag } => Event::StartHeading { level, tag },
            Event::EndHeading => Event::EndHeading,
            Event::StartAlignment { kind, tag } => Event::StartAlignment { kind, tag },
            Event::EndAlignment => Event::EndAlignment,
            Event::StartSpoiler { tag } => Event::StartSpoiler { tag },
            Event::EndSpoiler => Event::EndSpoiler,
            Event::StartIndent { tag } => Event::StartIndent { tag },
            Event::EndIndent => Event::EndIndent,
            Event::StartBold { tag } => Event::StartBold { tag },
            Event::EndBold => Event::EndBold,
            Event::StartItalic { tag } => Event::StartItalic { tag },
            Event::EndItalic => Event::EndItalic,
            Event::StartUnderline { tag } => Event::StartUnderline { tag },
            Event::EndUnderline => Event::EndUnderline,
            Event::StartStrikethrough { tag } => Event::StartStrikethrough { tag },
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartSubscript { tag } => Event::StartSubscript { tag },
            Event::EndSubscript => Event::EndSubscript,
            Event::StartSuperscript { tag } => Event::StartSuperscript { tag },
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartLink { tag } => Event::StartLink { tag },
            Event::EndLink => Event::EndLink,
            Event::StartEmail { tag } => Event::StartEmail { tag },
            Event::EndEmail => Event::EndEmail,
            Event::StartColor { tag } => Event::StartColor { tag },
            Event::EndColor => Event::EndColor,
            Event::StartSize { tag } => Event::StartSize { tag },
            Event::EndSize => Event::EndSize,
            Event::StartFont { tag } => Event::StartFont { tag },
            Event::EndFont => Event::EndFont,
            Event::StartSpan { name, tag } => Event::StartSpan { name, tag },
            Event::EndSpan => Event::EndSpan,
            Event::BlankLines { count } => Event::BlankLines { count },
            Event::CodeBlock { tag, content } => Event::CodeBlock {
                tag,
                content: own(content),
            },
            Event::Preformatted { tag, content } => Event::Preformatted {
                tag,
                content: own(content),
            },
            Event::HorizontalRule { tag, has_end_tag } => {
                Event::HorizontalRule { tag, has_end_tag }
            }
            Event::Text(text) => Event::Text(own(text)),
            Event::LineBreak => Event::LineBreak,
            Event::BareLink { tag, url } => Event::BareLink { tag, url: own(url) },
            Event::BareEmail { tag, addr } => Event::BareEmail {
                tag,
                addr: own(addr),
            },
            Event::InlineCode { tag, content } => Event::InlineCode {
                tag,
                content: own(content),
            },
            Event::Noparse { tag, content } => Event::Noparse {
                tag,
                content: own(content),
            },
            Event::InlineImage { tag, url } => Event::InlineImage {
                tag,
                url: url.map(own),
            },
            Event::Media { name, tag, content } => Event::Media {
                name,
                tag,
                content: own(content),
            },
        }
    }
}

// ── From the parser ───────────────────────────────────────────────────────────

/// Takes the events a [`Machine`](crate::machine::Machine) produces.
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) trait EventSink<'s> {
    fn event(&mut self, event: Event<'s>);
}

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'s, S: EventSink<'s>> Sink<'s> for S {
    fn open(&mut self, node: Node, detail: u8, tag: Tag, _: usize) {
        self.event(match node {
            Node::Paragraph => Event::StartParagraph,
            Node::Block(kind) => match kind {
                BlockKind::Quote => Event::StartBlockquote { tag },
                BlockKind::List => Event::StartList { tag },
                BlockKind::Item => Event::StartListItem { tag },
                BlockKind::Table => Event::StartTable { tag },
                BlockKind::Row => Event::StartTableRow { tag },
                BlockKind::Cell => Event::StartTableCell {
                    is_header: detail == 1,
                    tag,
                },
                BlockKind::Heading => Event::StartHeading { level: detail, tag },
                BlockKind::Align(kind) => Event::StartAlignment { kind, tag },
                BlockKind::Spoiler => Event::StartSpoiler { tag },
                BlockKind::Indent => Event::StartIndent { tag },
            },
            Node::Format(kind) => match kind {
                FormatKind::Bold => Event::StartBold { tag },
                FormatKind::Italic => Event::StartItalic { tag },
                FormatKind::Underline => Event::StartUnderline { tag },
                FormatKind::Strikethrough => Event::StartStrikethrough { tag },
                FormatKind::Subscript => Event::StartSubscript { tag },
                FormatKind::Superscript => Event::StartSuperscript { tag },
                FormatKind::Link => Event::StartLink { tag },
                FormatKind::Email => Event::StartEmail { tag },
                FormatKind::Color => Event::StartColor { tag },
                FormatKind::Size => Event::StartSize { tag },
                FormatKind::Font => Event::StartFont { tag },
                FormatKind::Other(name) => Event::StartSpan {
                    name: Cow::Borrowed(name),
                    tag,
                },
            },
        });
    }

    fn close(&mut self, node: Node, _: usize) {
        self.event(match node {
            Node::Paragraph => Event::EndParagraph,
            Node::Block(kind) => match kind {
                BlockKind::Quote => Event::EndBlockquote,
                BlockKind::List => Event::EndList,
                BlockKind::Item => Event::EndListItem,
                BlockKind::Table => Event::EndTable,
                BlockKind::Row => Event::EndTableRow,
                BlockKind::Cell => Event::EndTableCell,
                BlockKind::Heading => Event::EndHeading,
                BlockKind::Align(_) => Event::EndAlignment,
                BlockKind::Spoiler => Event::EndSpoiler,
                BlockKind::Indent => Event::EndIndent,
            },
            Node::Format(kind) => match kind {
                FormatKind::Bold => Event::EndBold,
                FormatKind::Italic => Event::EndItalic,
                FormatKind::Underline => Event::EndUnderline,
                FormatKind::Strikethrough => Event::EndStrikethrough,
                FormatKind::Subscript => Event::EndSubscript,
                FormatKind::Superscript => Event::EndSuperscript,
                FormatKind::Link => Event::EndLink,
                FormatKind::Email => Event::EndEmail,
                FormatKind::Color => Event::EndColor,
                FormatKind::Size => Event::EndSize,
                FormatKind::Font => Event::EndFont,
                FormatKind::Other(_) => Event::EndSpan,
            },
        });
    }

    fn text(&mut self, text: Cow<'s, str>, _: Span) {
        self.event(Event::Text(text));
    }

    fn line_break(&mut self, _: Span) {
        self.event(Event::LineBreak);
    }

    fn blank_lines(&mut self, count: usize, _: Span) {
        self.event(Event::BlankLines { count });
    }

    fn rule(&mut self, tag: Tag, has_end_tag: bool, _: Span) {
        self.event(Event::HorizontalRule { tag, has_end_tag });
    }

    fn verbatim(&mut self, kind: VerbatimKind, tag: Tag, content: Cow<'s, str>, _: Span) {
        self.event(match kind {
            VerbatimKind::Code => Event::CodeBlock { tag, content },
            VerbatimKind::Pre => Event::Preformatted { tag, content },
            VerbatimKind::InlineCode => Event::InlineCode { tag, content },
            VerbatimKind::Noparse => Event::Noparse { tag, content },
        });
    }

    fn uri(&mut self, kind: UriKind, tag: Tag, content: Option<Cow<'s, str>>, _: Span) {
        self.event(match kind {
            UriKind::Url => Event::BareLink {
                tag,
                url: content.unwrap_or_default(),
            },
            UriKind::Email => Event::BareEmail {
                tag,
                addr: content.unwrap_or_default(),
            },
            UriKind::Image => Event::InlineImage { tag, url: content },
            UriKind::Media(name) => Event::Media {
                name: Cow::Borrowed(name),
                tag,
                content: content.unwrap_or_default(),
            },
        });
    }
}

// ── Pull iterator ─────────────────────────────────────────────────────────────

/// Iterator over the [`Event`]s of a BBCode document. It is the parser: each
/// `next()` parses just far enough to produce an event.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    window: Window<'a>,
    machine: Machine,
    /// Events of the last token that haven't been returned yet.
    queue: EventQueue<'a>,
}

#[cfg(feature = "reader-streaming")]
#[derive(Default)]
struct EventQueue<'a>(VecDeque<Event<'a>>);

#[cfg(feature = "reader-streaming")]
impl<'a> EventSink<'a> for EventQueue<'a> {
    fn event(&mut self, event: Event<'a>) {
        self.0.push_back(event);
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(event) = self.queue.0.pop_front() {
                return Some(event);
            }
            if self.machine.step(&self.window, &mut self.queue) != Step::Progress {
                return self.queue.0.pop_front();
            }
        }
    }
}

#[cfg(feature = "reader-streaming")]
impl std::iter::FusedIterator for EventIter<'_> {}

#[cfg(feature = "reader-streaming")]
pub(crate) fn events(input: &[u8]) -> EventIter<'_> {
    EventIter {
        window: Window::whole(input),
        machine: Machine::new(),
        queue: EventQueue::default(),
    }
}

/// Parse BBCode input and return a streaming iterator of events.
#[cfg(feature = "reader-streaming")]
pub fn events_str(input: &str) -> EventIter<'_> {
    events(input.as_bytes())
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    #[test]
    fn borrows_text_from_the_input() {
        let events: Vec<_> = events_str("[b]hi[/b]").collect();
        assert_eq!(
            events,
            [
                Event::StartParagraph,
                Event::StartBold {
                    tag: Tag::default()
                },
                Event::Text("hi".into()),
                Event::EndBold,
                Event::EndParagraph,
            ]
        );
        assert!(matches!(events[2], Event::Text(Cow::Borrowed(_))));
    }

    #[test]
    fn offsets_and_text_survive_invalid_utf8() {
        let events: Vec<_> = events(b"\xff[b]x[/b]").collect();
        assert_eq!(events[1], Event::Text("\u{fffd}".into()));
        assert_eq!(events[3], Event::Text("x".into()));
    }
}
