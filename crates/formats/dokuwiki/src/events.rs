//! Event types and the pull iterator over a document in memory.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::{Align, Diagnostic, LinkSyntax, Separator, Span};
use crate::machine::{
    CellProps, CodeParts, Container, ImageParts, LabelParts, Machine, Sink, State,
};
use crate::scan::Mode;

/// A streaming event from a DokuWiki document. Fields match those of the AST.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    // -- Block events --------------------------------------------------------
    // Blocks other than paragraphs and headlines also occur in footnotes, among inline events.
    StartParagraph,
    EndParagraph,
    /// Followed by at most one [`Event::Text`]: headlines hold no markup.
    StartHeading {
        level: u8,
    },
    EndHeading,
    StartBlockquote,
    EndBlockquote,
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem,
    EndListItem,
    /// Also occurs inside list items, table cells and footnotes, like [`Event::FileBlock`] and
    /// [`Event::RawBlock`].
    CodeBlock {
        language: Option<Cow<'a, str>>,
        filename: Option<Cow<'a, str>>,
        options: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    FileBlock {
        language: Option<Cow<'a, str>>,
        filename: Option<Cow<'a, str>>,
        options: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    Preformatted {
        content: Cow<'a, str>,
    },
    HorizontalRule,
    StartTable,
    EndTable,
    StartTableRow {
        is_header: bool,
        closed_by: Option<Separator>,
    },
    EndTableRow,
    StartTableCell {
        is_header: bool,
        align: Option<Align>,
        colspan: usize,
        continues_above: bool,
    },
    EndTableCell,
    RawBlock {
        format: Cow<'a, str>,
        content: Cow<'a, str>,
    },

    // -- Inline events -------------------------------------------------------
    Text(Cow<'a, str>),
    SoftBreak,
    LineBreak,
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
    StartCode,
    EndCode,
    Nowiki {
        content: Cow<'a, str>,
        tag: bool,
    },
    /// Followed by the label, if there is one: an [`Event::Text`] or [`Event::InlineImage`].
    StartLink {
        url: Cow<'a, str>,
        syntax: LinkSyntax,
    },
    EndLink,
    InlineImage {
        url: Cow<'a, str>,
        params: Option<Cow<'a, str>>,
        alt: Option<Cow<'a, str>>,
        align: Option<Align>,
    },
    StartFootnote,
    EndFootnote,
    Entity(Cow<'a, str>),
    Smiley(Cow<'a, str>),
    Macro {
        name: Cow<'a, str>,
    },
    Rss {
        source: Cow<'a, str>,
    },
    RawInline {
        format: Cow<'a, str>,
        content: Cow<'a, str>,
    },
}

/// An event that borrows nothing from the input.
pub type OwnedEvent = Event<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl Event<'_> {
    /// Convert to an owned event.
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::StartBlockquote => Event::StartBlockquote,
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartList { ordered } => Event::StartList { ordered },
            Event::EndList => Event::EndList,
            Event::StartListItem => Event::StartListItem,
            Event::EndListItem => Event::EndListItem,
            Event::CodeBlock {
                language,
                filename,
                options,
                content,
            } => Event::CodeBlock {
                language: language.map(own),
                filename: filename.map(own),
                options: options.map(own),
                content: own(content),
            },
            Event::FileBlock {
                language,
                filename,
                options,
                content,
            } => Event::FileBlock {
                language: language.map(own),
                filename: filename.map(own),
                options: options.map(own),
                content: own(content),
            },
            Event::Preformatted { content } => Event::Preformatted {
                content: own(content),
            },
            Event::HorizontalRule => Event::HorizontalRule,
            Event::StartTable => Event::StartTable,
            Event::EndTable => Event::EndTable,
            Event::StartTableRow {
                is_header,
                closed_by,
            } => Event::StartTableRow {
                is_header,
                closed_by,
            },
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell {
                is_header,
                align,
                colspan,
                continues_above,
            } => Event::StartTableCell {
                is_header,
                align,
                colspan,
                continues_above,
            },
            Event::EndTableCell => Event::EndTableCell,
            Event::RawBlock { format, content } => Event::RawBlock {
                format: own(format),
                content: own(content),
            },
            Event::Text(s) => Event::Text(own(s)),
            Event::SoftBreak => Event::SoftBreak,
            Event::LineBreak => Event::LineBreak,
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
            Event::StartCode => Event::StartCode,
            Event::EndCode => Event::EndCode,
            Event::Nowiki { content, tag } => Event::Nowiki {
                content: own(content),
                tag,
            },
            Event::StartLink { url, syntax } => Event::StartLink {
                url: own(url),
                syntax,
            },
            Event::EndLink => Event::EndLink,
            Event::InlineImage {
                url,
                params,
                alt,
                align,
            } => Event::InlineImage {
                url: own(url),
                params: params.map(own),
                alt: alt.map(own),
                align,
            },
            Event::StartFootnote => Event::StartFootnote,
            Event::EndFootnote => Event::EndFootnote,
            Event::Entity(s) => Event::Entity(own(s)),
            Event::Smiley(s) => Event::Smiley(own(s)),
            Event::Macro { name } => Event::Macro { name: own(name) },
            Event::Rss { source } => Event::Rss {
                source: own(source),
            },
            Event::RawInline { format, content } => Event::RawInline {
                format: own(format),
                content: own(content),
            },
        }
    }
}

/// Events of the constructs parsed but not yet delivered.
#[derive(Default)]
pub(crate) struct Queue<'a> {
    pub(crate) events: VecDeque<(Event<'a>, Span)>,
    pub(crate) open: Vec<OpenEvent>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// A container whose end hasn't been reached.
#[derive(Clone, Copy)]
pub(crate) struct OpenEvent {
    start: usize,
    /// Where its start event was queued. Only used for table rows and cells, whose fields are
    /// known only at the end: those are parsed in one step, so the event is still there.
    index: usize,
}

impl<'a> Queue<'a> {
    fn push(&mut self, event: Event<'a>, span: Span) {
        self.events.push_back((event, span));
    }

    fn set_start(&mut self, event: Event<'a>) {
        if let Some(open) = self.open.last() {
            self.events[open.index].0 = event;
        }
    }
}

impl<'a> Sink<'a> for Queue<'a> {
    fn open(&mut self, container: Container, start: usize) {
        let event = match container {
            Container::Paragraph => Event::StartParagraph,
            Container::Blockquote => Event::StartBlockquote,
            Container::List { ordered } => Event::StartList { ordered },
            Container::ListItem => Event::StartListItem,
            Container::Table => Event::StartTable,
            Container::TableRow => Event::StartTableRow {
                is_header: false,
                closed_by: None,
            },
            Container::TableCell => Event::StartTableCell {
                is_header: false,
                align: None,
                colspan: 1,
                continues_above: false,
            },
            Container::Inline(mode) => match mode {
                Mode::Bold => Event::StartBold,
                Mode::Italic => Event::StartItalic,
                Mode::Underline => Event::StartUnderline,
                Mode::Code => Event::StartCode,
                Mode::Subscript => Event::StartSubscript,
                Mode::Superscript => Event::StartSuperscript,
                Mode::Strikethrough => Event::StartStrikethrough,
                Mode::Footnote => Event::StartFootnote,
            },
        };
        self.open.push(OpenEvent {
            start,
            index: self.events.len(),
        });
        self.push(event, Span::new(start, start));
    }

    fn close(&mut self, container: Container, end: usize) {
        let event = match container {
            Container::Paragraph => Event::EndParagraph,
            Container::Blockquote => Event::EndBlockquote,
            Container::List { .. } => Event::EndList,
            Container::ListItem => Event::EndListItem,
            Container::Table => Event::EndTable,
            Container::TableRow => Event::EndTableRow,
            Container::TableCell => Event::EndTableCell,
            Container::Inline(mode) => match mode {
                Mode::Bold => Event::EndBold,
                Mode::Italic => Event::EndItalic,
                Mode::Underline => Event::EndUnderline,
                Mode::Code => Event::EndCode,
                Mode::Subscript => Event::EndSubscript,
                Mode::Superscript => Event::EndSuperscript,
                Mode::Strikethrough => Event::EndStrikethrough,
                Mode::Footnote => Event::EndFootnote,
            },
        };
        let start = self.open.pop().map_or(end, |open| open.start);
        self.push(event, Span::new(start, end));
    }

    fn cell(&mut self, props: CellProps) {
        self.set_start(Event::StartTableCell {
            is_header: props.is_header,
            align: props.align,
            colspan: props.colspan,
            continues_above: props.continues_above,
        });
    }

    fn row(&mut self, is_header: bool, closed_by: Option<Separator>) {
        self.set_start(Event::StartTableRow {
            is_header,
            closed_by,
        });
    }

    fn heading(&mut self, level: u8, text: Cow<'a, str>, span: Span) {
        self.push(
            Event::StartHeading { level },
            Span::new(span.start, span.start),
        );
        if !text.is_empty() {
            self.push(Event::Text(text), span);
        }
        self.push(Event::EndHeading, span);
    }

    fn horizontal_rule(&mut self, span: Span) {
        self.push(Event::HorizontalRule, span);
    }

    fn preformatted(&mut self, content: Cow<'a, str>, span: Span) {
        self.push(Event::Preformatted { content }, span);
    }

    fn code(&mut self, code: CodeParts<'a>, span: Span) {
        let CodeParts {
            file,
            language,
            filename,
            options,
            content,
        } = code;
        let event = if file {
            Event::FileBlock {
                language,
                filename,
                options,
                content,
            }
        } else {
            Event::CodeBlock {
                language,
                filename,
                options,
                content,
            }
        };
        self.push(event, span);
    }

    fn raw_block(&mut self, format: &'static str, content: Cow<'a, str>, span: Span) {
        let format = format.into();
        self.push(Event::RawBlock { format, content }, span);
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.push(Event::Text(text), span);
    }

    fn soft_break(&mut self, span: Span) {
        self.push(Event::SoftBreak, span);
    }

    fn line_break(&mut self, span: Span) {
        self.push(Event::LineBreak, span);
    }

    fn entity(&mut self, source: Cow<'a, str>, span: Span) {
        self.push(Event::Entity(source), span);
    }

    fn smiley(&mut self, source: Cow<'a, str>, span: Span) {
        self.push(Event::Smiley(source), span);
    }

    fn control_macro(&mut self, name: Cow<'a, str>, span: Span) {
        self.push(Event::Macro { name }, span);
    }

    fn rss(&mut self, source: Cow<'a, str>, span: Span) {
        self.push(Event::Rss { source }, span);
    }

    fn nowiki(&mut self, content: Cow<'a, str>, tag: bool, span: Span) {
        self.push(Event::Nowiki { content, tag }, span);
    }

    fn raw_inline(&mut self, format: &'static str, content: Cow<'a, str>, span: Span) {
        let format = format.into();
        self.push(Event::RawInline { format, content }, span);
    }

    fn link(
        &mut self,
        url: Cow<'a, str>,
        label: Option<(LabelParts<'a>, Span)>,
        syntax: LinkSyntax,
        span: Span,
    ) {
        self.push(
            Event::StartLink { url, syntax },
            Span::new(span.start, span.start),
        );
        match label {
            Some((LabelParts::Text(s), span)) => self.push(Event::Text(s), span),
            Some((LabelParts::Image(image), span)) => self.image(image, span),
            None => {}
        }
        self.push(Event::EndLink, span);
    }

    fn image(&mut self, image: ImageParts<'a>, span: Span) {
        self.push(
            Event::InlineImage {
                url: image.url,
                params: image.params,
                alt: image.alt,
                align: image.align,
            },
            span,
        );
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}

/// Pull parser over a document in memory. Each call to `next` parses at most one construct: a
/// paragraph, list item, table row, run of quote lines at one depth, or other block.
pub struct EventIter<'a> {
    machine: Machine<'a>,
    queue: Queue<'a>,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            machine: Machine::new(input, 0, true, State::new()),
            queue: Queue::default(),
        }
    }

    /// Like `next()`, with the event's byte range in the input. The range of an `End*` event
    /// covers the whole construct; that of a `Start*` event is empty, at the construct's start.
    pub fn next_with_span(&mut self) -> Option<(Event<'a>, Span)> {
        loop {
            if let Some(item) = self.queue.events.pop_front() {
                return Some(item);
            }
            if !matches!(self.machine.step(&mut self.queue), Ok(true)) {
                return None;
            }
        }
    }

    /// Removes and returns the diagnostics of what has been parsed so far.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.queue.diagnostics)
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        self.next_with_span().map(|(event, _)| event)
    }
}

/// Parse `input` and return an iterator over its events.
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input.as_bytes())
}
