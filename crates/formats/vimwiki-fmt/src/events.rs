//! Events, and the pull reader: the parser is the iterator.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

use crate::ast::{CellKind, CodeDelimiter, ColumnAlign, CommentStyle, PlaceholderKind, QuoteStyle};
#[cfg(feature = "reader-streaming")]
use crate::ast::{Diagnostic, Span};
#[cfg(feature = "reader-streaming")]
use crate::block::Reader;
#[cfg(feature = "reader-streaming")]
use crate::sink::EventSink;

/// A VimWiki parse event. See the AST type of the same name for what each field means.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: usize,
        centered: bool,
    },
    EndHeading,
    StartBlockquote {
        style: QuoteStyle,
    },
    EndBlockquote,
    StartList {
        ordered: bool,
        indent: usize,
    },
    EndList,
    StartListItem {
        marker: Cow<'a, str>,
        checkbox: Option<char>,
    },
    EndListItem,
    StartCodeBlock {
        attributes: Option<Cow<'a, str>>,
    },
    /// One line of a code block, without its line terminator.
    CodeLine(Cow<'a, str>),
    EndCodeBlock,
    StartMathBlock {
        environment: Option<Cow<'a, str>>,
    },
    /// One line of a math block, without its line terminator.
    MathLine(Cow<'a, str>),
    EndMathBlock,
    HorizontalRule,
    StartTable {
        centered: bool,
    },
    EndTable,
    TableSeparator(Vec<ColumnAlign>),
    StartTableRow,
    EndTableRow,
    StartTableCell {
        kind: CellKind,
    },
    EndTableCell,
    StartDefinitionList,
    EndDefinitionList,
    /// Begins a new item. Absent for a definition that has no term.
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc {
        on_term_line: bool,
    },
    EndDefinitionDesc,
    /// Occurs where a comment line can.
    Placeholder {
        kind: PlaceholderKind,
        value: Option<Cow<'a, str>>,
    },
    PlainHtml(Cow<'a, str>),
    /// Occurs between blocks, between table rows, and among inlines. At least one `CommentLine`
    /// follows.
    StartComment {
        style: CommentStyle,
    },
    /// One line of a comment, without its line terminator.
    CommentLine(Cow<'a, str>),
    EndComment,

    Text(Cow<'a, str>),
    SoftBreak,
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartStrikethrough,
    EndStrikethrough,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    InlineCode {
        code: Cow<'a, str>,
        delimiter: CodeDelimiter,
    },
    InlineMath(Cow<'a, str>),
    /// The description's inlines follow, up to `EndLink`. Without a description (`[[url]]`)
    /// nothing does.
    StartLink {
        url: Cow<'a, str>,
        described: bool,
    },
    EndLink,
    InlineImage {
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        style: Option<Cow<'a, str>>,
    },
    Url(Cow<'a, str>),
    /// Tag names separated by `:`, without the outer colons.
    Tags(Cow<'a, str>),
    InlineHtml(Cow<'a, str>),
    Keyword(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level, centered } => Event::StartHeading { level, centered },
            Event::EndHeading => Event::EndHeading,
            Event::StartBlockquote { style } => Event::StartBlockquote { style },
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartList { ordered, indent } => Event::StartList { ordered, indent },
            Event::EndList => Event::EndList,
            Event::StartListItem { marker, checkbox } => Event::StartListItem {
                marker: own(marker),
                checkbox,
            },
            Event::EndListItem => Event::EndListItem,
            Event::StartCodeBlock { attributes } => Event::StartCodeBlock {
                attributes: attributes.map(own),
            },
            Event::CodeLine(line) => Event::CodeLine(own(line)),
            Event::EndCodeBlock => Event::EndCodeBlock,
            Event::StartMathBlock { environment } => Event::StartMathBlock {
                environment: environment.map(own),
            },
            Event::MathLine(line) => Event::MathLine(own(line)),
            Event::EndMathBlock => Event::EndMathBlock,
            Event::HorizontalRule => Event::HorizontalRule,
            Event::StartTable { centered } => Event::StartTable { centered },
            Event::EndTable => Event::EndTable,
            Event::TableSeparator(columns) => Event::TableSeparator(columns),
            Event::StartTableRow => Event::StartTableRow,
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell { kind } => Event::StartTableCell { kind },
            Event::EndTableCell => Event::EndTableCell,
            Event::StartDefinitionList => Event::StartDefinitionList,
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm => Event::StartDefinitionTerm,
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc { on_term_line } => {
                Event::StartDefinitionDesc { on_term_line }
            }
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::Placeholder { kind, value } => Event::Placeholder {
                kind,
                value: value.map(own),
            },
            Event::PlainHtml(html) => Event::PlainHtml(own(html)),
            Event::StartComment { style } => Event::StartComment { style },
            Event::CommentLine(line) => Event::CommentLine(own(line)),
            Event::EndComment => Event::EndComment,
            Event::Text(text) => Event::Text(own(text)),
            Event::SoftBreak => Event::SoftBreak,
            Event::StartBold => Event::StartBold,
            Event::EndBold => Event::EndBold,
            Event::StartItalic => Event::StartItalic,
            Event::EndItalic => Event::EndItalic,
            Event::StartStrikethrough => Event::StartStrikethrough,
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartSuperscript => Event::StartSuperscript,
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartSubscript => Event::StartSubscript,
            Event::EndSubscript => Event::EndSubscript,
            Event::InlineCode { code, delimiter } => Event::InlineCode {
                code: own(code),
                delimiter,
            },
            Event::InlineMath(math) => Event::InlineMath(own(math)),
            Event::StartLink { url, described } => Event::StartLink {
                url: own(url),
                described,
            },
            Event::EndLink => Event::EndLink,
            Event::InlineImage { url, alt, style } => Event::InlineImage {
                url: own(url),
                alt: alt.map(own),
                style: style.map(own),
            },
            Event::Url(url) => Event::Url(own(url)),
            Event::Tags(tags) => Event::Tags(own(tags)),
            Event::InlineHtml(tag) => Event::InlineHtml(own(tag)),
            Event::Keyword(word) => Event::Keyword(own(word)),
        }
    }
}

/// Iterator over the events of an in-memory document.
///
/// Holds the parser state and the events of the line it last parsed; `next()` parses another line
/// when those run out.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    rest: &'a [u8],
    reader: Reader,
    queue: VecDeque<(Event<'a>, Span)>,
    span: Span,
    finished: bool,
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub fn new(input: &'a str) -> Self {
        Self::from_bytes(input.as_bytes())
    }

    /// Invalid UTF-8 is replaced with U+FFFD, with a diagnostic.
    pub fn from_bytes(input: &'a [u8]) -> Self {
        EventIter {
            rest: input,
            reader: Reader::default(),
            queue: VecDeque::new(),
            span: Span::NONE,
            finished: false,
        }
    }

    /// Source range of the event last returned by `next()`. For a `Start*` event it covers the
    /// opening delimiter, for an `End*` event the closing one (empty where the format has none).
    pub fn span(&self) -> Span {
        self.span
    }

    /// Diagnostics for the input consumed so far, except those already taken.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.reader.diagnostics()
    }

    /// Diagnostics since the last call. They accumulate until taken.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        self.reader.take_diagnostics()
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some((event, span)) = self.queue.pop_front() {
                self.span = span;
                return Some(event);
            }
            if self.finished {
                return None;
            }
            let queue = &mut self.queue;
            let mut sink = EventSink(|event, span| queue.push_back((event, span)));
            match self.reader.step(self.rest, true, &mut sink) {
                Some(consumed) => self.rest = &self.rest[consumed..],
                None => {
                    self.reader.finish(&mut sink);
                    self.finished = true;
                }
            }
        }
    }
}

/// Iterate over the events of `input` without building a document.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input)
}
