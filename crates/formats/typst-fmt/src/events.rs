//! Pull reader: [`EventIter`] walks `typst-syntax`'s tree one node at a time.
//!
//! `typst-syntax` can only parse a complete `&str`, so its tree exists before
//! the first event. Beyond that tree the iterator holds the path to the
//! current node and the events of the current step.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

use crate::ast::{LinkForm, RowKind, Span, TypstDoc};
#[cfg(feature = "reader-ast")]
use crate::build::TreeBuilder;
use crate::sink::{Sink, visit};
#[cfg(feature = "reader-streaming")]
use crate::walk::Walker;

/// One step of a document in reading order. See [`crate::ast`] for the
/// meaning of the constructs and their fields.
///
/// `Image`, `Label`, `Comment`, `Raw` and `StartCall` are inline if the
/// innermost open construct holds inline content, and blocks otherwise.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    StartDocument,
    EndDocument,
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: usize,
    },
    EndHeading,
    CodeBlock {
        lang: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
        fence: usize,
    },
    StartList {
        ordered: bool,
        tight: bool,
    },
    EndList,
    StartListItem {
        number: Option<u64>,
    },
    EndListItem,
    StartDefinitionList {
        tight: bool,
    },
    EndDefinitionList,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    /// A comment between two items of the innermost list.
    ListComment(Cow<'a, str>),
    StartQuote {
        args: Option<Cow<'a, str>>,
    },
    EndQuote,
    StartTable {
        columns: usize,
        tracks: Option<Cow<'a, str>>,
        args: Option<Cow<'a, str>>,
    },
    EndTable,
    StartTableRow {
        kind: RowKind,
    },
    EndTableRow,
    StartTableCell {
        colspan: usize,
        rowspan: usize,
        args: Option<Cow<'a, str>>,
    },
    EndTableCell,
    /// The blocks up to `StartCaption` or `EndFigure` are the body.
    StartFigure {
        content: bool,
        args: Option<Cow<'a, str>>,
    },
    EndFigure,
    StartCaption,
    EndCaption,
    HorizontalRule,
    Image {
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        args: Option<Cow<'a, str>>,
    },
    StartCall {
        name: Cow<'a, str>,
        args: Option<Cow<'a, str>>,
    },
    EndCall,
    Label(Cow<'a, str>),
    Comment(Cow<'a, str>),
    Raw(Cow<'a, str>),
    Text(Cow<'a, str>),
    StartStrong {
        call: bool,
    },
    EndStrong,
    StartEmph {
        call: bool,
    },
    EndEmph,
    StartUnderline,
    EndUnderline,
    StartStrike,
    EndStrike,
    StartSubscript,
    EndSubscript,
    StartSuperscript,
    EndSuperscript,
    StartSmallCaps,
    EndSmallCaps,
    StartFootnote,
    EndFootnote,
    Code {
        lang: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
        fence: usize,
    },
    StartLink {
        url: Cow<'a, str>,
        form: LinkForm,
    },
    EndLink,
    LineBreak,
    SoftBreak,
    Parbreak,
    MathInline(Cow<'a, str>),
    MathDisplay(Cow<'a, str>),
    SmartQuote {
        double: bool,
    },
    Shorthand(Cow<'a, str>),
    /// Holds the supplement, if `supplement` is set.
    StartRef {
        target: Cow<'a, str>,
        supplement: bool,
    },
    EndRef,
}

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl Event<'_> {
    /// Detach the event from the input it borrows from.
    pub fn into_owned(self) -> Event<'static> {
        use Event::*;
        match self {
            StartDocument => StartDocument,
            EndDocument => EndDocument,
            StartParagraph => StartParagraph,
            EndParagraph => EndParagraph,
            StartHeading { level } => StartHeading { level },
            EndHeading => EndHeading,
            CodeBlock {
                lang,
                content,
                fence,
            } => CodeBlock {
                lang: lang.map(own),
                content: own(content),
                fence,
            },
            StartList { ordered, tight } => StartList { ordered, tight },
            EndList => EndList,
            StartListItem { number } => StartListItem { number },
            EndListItem => EndListItem,
            StartDefinitionList { tight } => StartDefinitionList { tight },
            EndDefinitionList => EndDefinitionList,
            StartDefinitionTerm => StartDefinitionTerm,
            EndDefinitionTerm => EndDefinitionTerm,
            StartDefinitionDesc => StartDefinitionDesc,
            EndDefinitionDesc => EndDefinitionDesc,
            ListComment(s) => ListComment(own(s)),
            StartQuote { args } => StartQuote {
                args: args.map(own),
            },
            EndQuote => EndQuote,
            StartTable {
                columns,
                tracks,
                args,
            } => StartTable {
                columns,
                tracks: tracks.map(own),
                args: args.map(own),
            },
            EndTable => EndTable,
            StartTableRow { kind } => StartTableRow { kind },
            EndTableRow => EndTableRow,
            StartTableCell {
                colspan,
                rowspan,
                args,
            } => StartTableCell {
                colspan,
                rowspan,
                args: args.map(own),
            },
            EndTableCell => EndTableCell,
            StartFigure { content, args } => StartFigure {
                content,
                args: args.map(own),
            },
            EndFigure => EndFigure,
            StartCaption => StartCaption,
            EndCaption => EndCaption,
            HorizontalRule => HorizontalRule,
            Image { url, alt, args } => Image {
                url: own(url),
                alt: alt.map(own),
                args: args.map(own),
            },
            StartCall { name, args } => StartCall {
                name: own(name),
                args: args.map(own),
            },
            EndCall => EndCall,
            Label(s) => Label(own(s)),
            Comment(s) => Comment(own(s)),
            Raw(s) => Raw(own(s)),
            Text(s) => Text(own(s)),
            StartStrong { call } => StartStrong { call },
            EndStrong => EndStrong,
            StartEmph { call } => StartEmph { call },
            EndEmph => EndEmph,
            StartUnderline => StartUnderline,
            EndUnderline => EndUnderline,
            StartStrike => StartStrike,
            EndStrike => EndStrike,
            StartSubscript => StartSubscript,
            EndSubscript => EndSubscript,
            StartSuperscript => StartSuperscript,
            EndSuperscript => EndSuperscript,
            StartSmallCaps => StartSmallCaps,
            EndSmallCaps => EndSmallCaps,
            StartFootnote => StartFootnote,
            EndFootnote => EndFootnote,
            Code {
                lang,
                content,
                fence,
            } => Code {
                lang: lang.map(own),
                content: own(content),
                fence,
            },
            StartLink { url, form } => StartLink {
                url: own(url),
                form,
            },
            EndLink => EndLink,
            LineBreak => LineBreak,
            SoftBreak => SoftBreak,
            Parbreak => Parbreak,
            MathInline(s) => MathInline(own(s)),
            MathDisplay(s) => MathDisplay(own(s)),
            SmartQuote { double } => SmartQuote { double },
            Shorthand(s) => Shorthand(own(s)),
            StartRef { target, supplement } => StartRef {
                target: own(target),
                supplement,
            },
            EndRef => EndRef,
        }
    }
}

/// Passes constructs on as events.
pub(crate) struct EventSink<'s, F> {
    /// The end events of the open constructs.
    pub ends: &'s mut Vec<Event<'static>>,
    pub emit: F,
}

impl<F> EventSink<'_, F> {
    fn start<'a>(&mut self, start: Event<'a>, end: Event<'static>)
    where
        F: FnMut(Event<'a>),
    {
        self.ends.push(end);
        (self.emit)(start);
    }
}

impl<'a, F: FnMut(Event<'a>)> Sink<'a> for EventSink<'_, F> {
    fn end(&mut self, _: Span) {
        if let Some(end) = self.ends.pop() {
            (self.emit)(end);
        }
    }

    fn start_document(&mut self, _: Span) {
        self.start(Event::StartDocument, Event::EndDocument);
    }

    fn start_paragraph(&mut self, _: Span) {
        self.start(Event::StartParagraph, Event::EndParagraph);
    }

    fn start_heading(&mut self, level: usize, _: Span) {
        self.start(Event::StartHeading { level }, Event::EndHeading);
    }

    fn start_list(&mut self, ordered: bool, tight: bool, _: Span) {
        self.start(Event::StartList { ordered, tight }, Event::EndList);
    }

    fn start_list_item(&mut self, number: Option<u64>, _: Span) {
        self.start(Event::StartListItem { number }, Event::EndListItem);
    }

    fn start_definition_list(&mut self, tight: bool, _: Span) {
        self.start(
            Event::StartDefinitionList { tight },
            Event::EndDefinitionList,
        );
    }

    fn start_term(&mut self, _: Span) {
        self.start(Event::StartDefinitionTerm, Event::EndDefinitionTerm);
    }

    fn start_desc(&mut self, _: Span) {
        self.start(Event::StartDefinitionDesc, Event::EndDefinitionDesc);
    }

    fn start_quote(&mut self, args: Option<Cow<'a, str>>, _: Span) {
        self.start(Event::StartQuote { args }, Event::EndQuote);
    }

    fn start_table(
        &mut self,
        columns: usize,
        tracks: Option<Cow<'a, str>>,
        args: Option<Cow<'a, str>>,
        _: Span,
    ) {
        self.start(
            Event::StartTable {
                columns,
                tracks,
                args,
            },
            Event::EndTable,
        );
    }

    fn start_table_row(&mut self, kind: RowKind, _: Span) {
        self.start(Event::StartTableRow { kind }, Event::EndTableRow);
    }

    fn start_table_cell(
        &mut self,
        colspan: usize,
        rowspan: usize,
        args: Option<Cow<'a, str>>,
        _: Span,
    ) {
        self.start(
            Event::StartTableCell {
                colspan,
                rowspan,
                args,
            },
            Event::EndTableCell,
        );
    }

    fn start_figure(&mut self, content: bool, args: Option<Cow<'a, str>>, _: Span) {
        self.start(Event::StartFigure { content, args }, Event::EndFigure);
    }

    fn start_caption(&mut self, _: Span) {
        self.start(Event::StartCaption, Event::EndCaption);
    }

    fn start_call(&mut self, name: Cow<'a, str>, args: Option<Cow<'a, str>>, _: Span) {
        self.start(Event::StartCall { name, args }, Event::EndCall);
    }

    fn start_strong(&mut self, call: bool, _: Span) {
        self.start(Event::StartStrong { call }, Event::EndStrong);
    }

    fn start_emph(&mut self, call: bool, _: Span) {
        self.start(Event::StartEmph { call }, Event::EndEmph);
    }

    fn start_underline(&mut self, _: Span) {
        self.start(Event::StartUnderline, Event::EndUnderline);
    }

    fn start_strike(&mut self, _: Span) {
        self.start(Event::StartStrike, Event::EndStrike);
    }

    fn start_subscript(&mut self, _: Span) {
        self.start(Event::StartSubscript, Event::EndSubscript);
    }

    fn start_superscript(&mut self, _: Span) {
        self.start(Event::StartSuperscript, Event::EndSuperscript);
    }

    fn start_small_caps(&mut self, _: Span) {
        self.start(Event::StartSmallCaps, Event::EndSmallCaps);
    }

    fn start_footnote(&mut self, _: Span) {
        self.start(Event::StartFootnote, Event::EndFootnote);
    }

    fn start_link(&mut self, url: Cow<'a, str>, form: LinkForm, _: Span) {
        self.start(Event::StartLink { url, form }, Event::EndLink);
    }

    fn start_ref(&mut self, target: Cow<'a, str>, supplement: bool, _: Span) {
        self.start(Event::StartRef { target, supplement }, Event::EndRef);
    }

    fn code_block(
        &mut self,
        lang: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
        fence: usize,
        _: Span,
    ) {
        (self.emit)(Event::CodeBlock {
            lang,
            content,
            fence,
        });
    }

    fn list_comment(&mut self, text: Cow<'a, str>, _: Span) {
        (self.emit)(Event::ListComment(text));
    }

    fn horizontal_rule(&mut self, _: Span) {
        (self.emit)(Event::HorizontalRule);
    }

    fn image(
        &mut self,
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        args: Option<Cow<'a, str>>,
        _: Span,
    ) {
        (self.emit)(Event::Image { url, alt, args });
    }

    fn label(&mut self, name: Cow<'a, str>, _: Span) {
        (self.emit)(Event::Label(name));
    }

    fn comment(&mut self, text: Cow<'a, str>, _: Span) {
        (self.emit)(Event::Comment(text));
    }

    fn raw(&mut self, source: Cow<'a, str>, _: Span) {
        (self.emit)(Event::Raw(source));
    }

    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        (self.emit)(Event::Text(text));
    }

    fn code(&mut self, lang: Option<Cow<'a, str>>, content: Cow<'a, str>, fence: usize, _: Span) {
        (self.emit)(Event::Code {
            lang,
            content,
            fence,
        });
    }

    fn line_break(&mut self, _: Span) {
        (self.emit)(Event::LineBreak);
    }

    fn soft_break(&mut self, _: Span) {
        (self.emit)(Event::SoftBreak);
    }

    fn parbreak(&mut self, _: Span) {
        (self.emit)(Event::Parbreak);
    }

    fn math_inline(&mut self, source: Cow<'a, str>, _: Span) {
        (self.emit)(Event::MathInline(source));
    }

    fn math_display(&mut self, source: Cow<'a, str>, _: Span) {
        (self.emit)(Event::MathDisplay(source));
    }

    fn smart_quote(&mut self, double: bool, _: Span) {
        (self.emit)(Event::SmartQuote { double });
    }

    fn shorthand(&mut self, source: Cow<'a, str>, _: Span) {
        (self.emit)(Event::Shorthand(source));
    }
}

/// Pass an event to a sink. An end event ends whatever is innermost.
#[cfg(any(feature = "reader-ast", feature = "writer-streaming"))]
pub(crate) fn feed<'a, S: Sink<'a>>(event: Event<'a>, sink: &mut S) {
    let span = Span::NONE;
    match event {
        Event::StartDocument => sink.start_document(span),
        Event::StartParagraph => sink.start_paragraph(span),
        Event::StartHeading { level } => sink.start_heading(level, span),
        Event::StartList { ordered, tight } => sink.start_list(ordered, tight, span),
        Event::StartListItem { number } => sink.start_list_item(number, span),
        Event::StartDefinitionList { tight } => sink.start_definition_list(tight, span),
        Event::StartDefinitionTerm => sink.start_term(span),
        Event::StartDefinitionDesc => sink.start_desc(span),
        Event::StartQuote { args } => sink.start_quote(args, span),
        Event::StartTable {
            columns,
            tracks,
            args,
        } => sink.start_table(columns, tracks, args, span),
        Event::StartTableRow { kind } => sink.start_table_row(kind, span),
        Event::StartTableCell {
            colspan,
            rowspan,
            args,
        } => sink.start_table_cell(colspan, rowspan, args, span),
        Event::StartFigure { content, args } => sink.start_figure(content, args, span),
        Event::StartCaption => sink.start_caption(span),
        Event::StartCall { name, args } => sink.start_call(name, args, span),
        Event::StartStrong { call } => sink.start_strong(call, span),
        Event::StartEmph { call } => sink.start_emph(call, span),
        Event::StartUnderline => sink.start_underline(span),
        Event::StartStrike => sink.start_strike(span),
        Event::StartSubscript => sink.start_subscript(span),
        Event::StartSuperscript => sink.start_superscript(span),
        Event::StartSmallCaps => sink.start_small_caps(span),
        Event::StartFootnote => sink.start_footnote(span),
        Event::StartLink { url, form } => sink.start_link(url, form, span),
        Event::StartRef { target, supplement } => sink.start_ref(target, supplement, span),
        Event::CodeBlock {
            lang,
            content,
            fence,
        } => sink.code_block(lang, content, fence, span),
        Event::ListComment(text) => sink.list_comment(text, span),
        Event::HorizontalRule => sink.horizontal_rule(span),
        Event::Image { url, alt, args } => sink.image(url, alt, args, span),
        Event::Label(name) => sink.label(name, span),
        Event::Comment(text) => sink.comment(text, span),
        Event::Raw(source) => sink.raw(source, span),
        Event::Text(text) => sink.text(text, span),
        Event::Code {
            lang,
            content,
            fence,
        } => sink.code(lang, content, fence, span),
        Event::LineBreak => sink.line_break(span),
        Event::SoftBreak => sink.soft_break(span),
        Event::Parbreak => sink.parbreak(span),
        Event::MathInline(source) => sink.math_inline(source, span),
        Event::MathDisplay(source) => sink.math_display(source, span),
        Event::SmartQuote { double } => sink.smart_quote(double, span),
        Event::Shorthand(source) => sink.shorthand(source, span),
        Event::EndDocument
        | Event::EndParagraph
        | Event::EndHeading
        | Event::EndList
        | Event::EndListItem
        | Event::EndDefinitionList
        | Event::EndDefinitionTerm
        | Event::EndDefinitionDesc
        | Event::EndQuote
        | Event::EndTable
        | Event::EndTableRow
        | Event::EndTableCell
        | Event::EndFigure
        | Event::EndCaption
        | Event::EndCall
        | Event::EndStrong
        | Event::EndEmph
        | Event::EndUnderline
        | Event::EndStrike
        | Event::EndSubscript
        | Event::EndSuperscript
        | Event::EndSmallCaps
        | Event::EndFootnote
        | Event::EndLink
        | Event::EndRef => sink.end(span),
    }
}

/// Iterator over the events of a Typst document.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    walker: Walker<'a>,
    queue: VecDeque<Event<'a>>,
    ends: Vec<Event<'static>>,
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub(crate) fn new(walker: Walker<'a>) -> Self {
        EventIter {
            walker,
            queue: VecDeque::new(),
            ends: Vec::new(),
        }
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            let queue = &mut self.queue;
            let mut sink = EventSink {
                ends: &mut self.ends,
                emit: |event| queue.push_back(event),
            };
            if !self.walker.step(&mut sink) {
                return None;
            }
        }
    }
}

/// Events of `input`.
#[cfg(feature = "reader-streaming")]
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter::new(Walker::new(input))
}

/// The events of an existing AST; equal to those of the source it was parsed
/// from.
pub fn events_from_doc(doc: &TypstDoc) -> Vec<Event<'_>> {
    let mut events = Vec::new();
    let mut sink = EventSink {
        ends: &mut Vec::new(),
        emit: |event| events.push(event),
    };
    visit(doc, &mut sink);
    events
}

/// Build an AST, without spans, from events. Constructs left open are closed
/// at the end; an end event that closes nothing is ignored.
#[cfg(feature = "reader-ast")]
pub fn collect_doc<'a>(events: impl IntoIterator<Item = Event<'a>>) -> TypstDoc {
    let mut builder = TreeBuilder::default();
    for event in events {
        feed(event, &mut builder);
    }
    builder.finish()
}
