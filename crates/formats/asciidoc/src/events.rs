//! Events and the pull iterator over them.

use crate::ast::*;
use crate::block::{Machine, Src};
use crate::sink::{Events, Rebased, Sink};
use crate::source::SpanMap;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;

/// An event of the AsciiDoc event stream.
///
/// Containers are a `Start…`/`End…` pair around the events of their content.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartDocument,
    EndDocument,

    StartParagraph {
        attrs: Attrs,
    },
    EndParagraph,
    StartHeading {
        level: usize,
        marker: HeadingMarker,
        attrs: Attrs,
    },
    EndHeading,
    Author {
        text: String,
    },
    Revision {
        text: String,
    },
    StartCodeBlock {
        language: Option<String>,
        literal: bool,
        form: BlockForm,
        attrs: Attrs,
    },
    /// Sent exactly once per code block.
    CodeBlockContent(Cow<'a, str>),
    EndCodeBlock,
    StartBlockquote {
        attribution: Option<String>,
        citation: Option<String>,
        verse: bool,
        form: BlockForm,
        attrs: Attrs,
    },
    EndBlockquote,
    StartList {
        ordered: bool,
        marker: String,
        attrs: Attrs,
    },
    EndList,
    StartListItem {
        checked: Option<bool>,
    },
    EndListItem,
    StartDefinitionList {
        marker: String,
        attrs: Attrs,
    },
    EndDefinitionList,
    /// Consecutive terms share the description that follows them. A term after
    /// a description begins a new item.
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    HorizontalRule {
        marker: String,
        attrs: Attrs,
    },
    PageBreak {
        attrs: Attrs,
    },
    Figure {
        image: ImageData,
        attrs: Attrs,
    },
    BlockMacro {
        name: String,
        target: String,
        text: String,
        attrs: Attrs,
    },
    StartDiv {
        kind: DivKind,
        form: BlockForm,
        attrs: Attrs,
    },
    EndDiv,
    RawBlock {
        format: String,
        content: String,
        form: BlockForm,
        attrs: Attrs,
    },
    MathBlock {
        content: String,
        flavor: Option<String>,
        form: BlockForm,
        attrs: Attrs,
    },
    StartTable {
        delimiter: String,
        attrs: Attrs,
    },
    EndTable,
    StartTableRow {
        is_header: bool,
    },
    EndTableRow,
    /// The content is block events if the cell's or its column's style is `a`,
    /// inline events otherwise.
    StartTableCell {
        spec: CellSpec,
    },
    EndTableCell,
    BlockComment {
        text: String,
        form: BlockForm,
        attrs: Attrs,
    },
    BlockDirective {
        name: String,
        target: String,
        text: String,
    },
    /// A document attribute entry; `value` is `None` if it unsets the attribute.
    Metadata {
        key: String,
        value: Option<String>,
    },
    OrphanAttributes {
        source: String,
    },

    Text(Cow<'a, str>),
    SoftBreak,
    LineBreak,
    StartStrong(Mark),
    EndStrong,
    StartEmphasis(Mark),
    EndEmphasis,
    StartCode(Mark),
    EndCode,
    StartSuperscript(Mark),
    EndSuperscript,
    StartSubscript(Mark),
    EndSubscript,
    StartHighlight(Mark),
    EndHighlight,
    StartStrikeout(Mark),
    EndStrikeout,
    StartUnderline(Mark),
    EndUnderline,
    StartSmallCaps(Mark),
    EndSmallCaps,
    StartStyled(Mark),
    EndStyled,
    StartQuoted {
        quote_type: QuoteType,
        mark: Mark,
    },
    EndQuoted,
    StartLink {
        url: String,
        resolved: Option<String>,
        target: Option<String>,
        form: LinkForm,
        attrs: AttrList,
    },
    EndLink,
    InlineImage {
        image: ImageData,
    },
    FootnoteRef {
        label: String,
    },
    StartFootnoteDef {
        label: Option<String>,
    },
    EndFootnoteDef,
    MathInline {
        content: String,
        flavor: Option<String>,
    },
    RawInline {
        format: String,
        content: String,
    },
    Passthrough {
        content: String,
        form: PassForm,
        children: Vec<Inline>,
    },
    Anchor {
        id: String,
        reftext: Option<String>,
        form: AnchorForm,
    },
    AttributeRef {
        name: String,
        value: Arc<str>,
        content: Arc<[Inline]>,
    },
    Symbol {
        source: String,
        text: String,
    },
    IndexTerm {
        terms: Vec<String>,
        visible: bool,
    },
    InlineMacro {
        name: String,
        target: String,
        text: String,
    },
    InlineComment {
        text: String,
    },
    InlineDirective {
        name: String,
        target: String,
        text: String,
    },
}

/// An event that borrows nothing from the input.
pub type OwnedEvent = Event<'static>;

macro_rules! rebuild {
    ($event:expr; units $($unit:ident)*; marks $($mark:ident)*; texts $($text:ident)*;
     structs $($name:ident { $($field:ident),* })*) => {
        match $event {
            $(Event::$unit => Event::$unit,)*
            $(Event::$mark(mark) => Event::$mark(mark),)*
            $(Event::$text(text) => Event::$text(Cow::Owned(text.into_owned())),)*
            $(Event::$name { $($field),* } => Event::$name { $($field),* },)*
        }
    };
}

impl Event<'_> {
    /// Copy borrowed text so that the event no longer depends on the input.
    pub fn into_owned(self) -> OwnedEvent {
        rebuild!(self;
            units StartDocument EndDocument EndParagraph EndHeading EndCodeBlock EndBlockquote
                EndList EndListItem EndDefinitionList StartDefinitionTerm EndDefinitionTerm
                StartDefinitionDesc EndDefinitionDesc EndDiv EndTable EndTableRow EndTableCell
                SoftBreak LineBreak EndStrong EndEmphasis EndCode EndSuperscript EndSubscript
                EndHighlight EndStrikeout EndUnderline EndSmallCaps EndStyled EndQuoted EndLink
                EndFootnoteDef;
            marks StartStrong StartEmphasis StartCode StartSuperscript StartSubscript
                StartHighlight StartStrikeout StartUnderline StartSmallCaps StartStyled;
            texts Text CodeBlockContent;
            structs
                StartParagraph { attrs }
                StartHeading { level, marker, attrs }
                Author { text }
                Revision { text }
                StartCodeBlock { language, literal, form, attrs }
                StartBlockquote { attribution, citation, verse, form, attrs }
                StartList { ordered, marker, attrs }
                StartListItem { checked }
                StartDefinitionList { marker, attrs }
                HorizontalRule { marker, attrs }
                PageBreak { attrs }
                Figure { image, attrs }
                BlockMacro { name, target, text, attrs }
                StartDiv { kind, form, attrs }
                RawBlock { format, content, form, attrs }
                MathBlock { content, flavor, form, attrs }
                StartTable { delimiter, attrs }
                StartTableRow { is_header }
                StartTableCell { spec }
                BlockComment { text, form, attrs }
                BlockDirective { name, target, text }
                Metadata { key, value }
                OrphanAttributes { source }
                StartQuoted { quote_type, mark }
                StartLink { url, resolved, target, form, attrs }
                InlineImage { image }
                FootnoteRef { label }
                StartFootnoteDef { label }
                MathInline { content, flavor }
                RawInline { format, content }
                Passthrough { content, form, children }
                Anchor { id, reftext, form }
                AttributeRef { name, value, content }
                Symbol { source, text }
                IndexTerm { terms, visible }
                InlineMacro { name, target, text }
                InlineComment { text }
                InlineDirective { name, target, text }
        )
    }
}

/// Pull iterator over the events of a document in memory.
///
/// `next()` advances the parser line by line until it completes an event, so
/// the iterator holds the open containers and the block being read.
pub struct EventIter<'a> {
    input: Cow<'a, str>,
    map: SpanMap,
    pos: usize,
    machine: Machine,
    events: Events<VecDeque<(Event<'a>, Span)>>,
    /// Number of diagnostics whose spans refer to the original input.
    mapped: usize,
    finished: bool,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a str) -> Self {
        Self::from_decoded(Cow::Borrowed(input), SpanMap::default())
    }

    pub(crate) fn from_decoded(input: Cow<'a, str>, map: SpanMap) -> Self {
        EventIter {
            input,
            map,
            pos: 0,
            machine: Machine::new(),
            events: Events::new(VecDeque::from([(Event::StartDocument, Span::NONE)])),
            mapped: 0,
            finished: false,
        }
    }

    pub(crate) fn add_diagnostic(&mut self, diagnostic: Diagnostic) {
        self.machine.diagnostics.push(diagnostic);
        self.mapped = self.machine.diagnostics.len();
    }

    /// Problems found in the part of the input read so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.machine.diagnostics
    }

    /// The next event with the byte range of its construct in the input. The
    /// range of a block's `Start…` event is empty, since its end isn't known
    /// yet; its `End…` event has the full range.
    pub fn next_with_span(&mut self) -> Option<(Event<'a>, Span)> {
        loop {
            if let Some(next) = self.events.target.pop_front() {
                return Some(next);
            }
            if self.finished {
                return None;
            }
            let machine = &mut self.machine;
            self.finished = match &self.input {
                Cow::Borrowed(text) => advance(machine, *text, &mut self.pos, &mut self.events),
                // Only invalid input is copied, so only this has spans to map.
                Cow::Owned(text) => {
                    let mut out = Rebased {
                        inner: &mut self.events,
                        map: &self.map,
                    };
                    advance(machine, text, &mut self.pos, &mut out)
                }
            };
            for diagnostic in &mut self.machine.diagnostics[self.mapped..] {
                diagnostic.span = self.map.span(diagnostic.span);
            }
            self.mapped = self.machine.diagnostics.len();
            if self.finished {
                let span = self.map.span(Span::new(0, self.input.len()));
                self.events.target.push_back((Event::EndDocument, span));
            }
        }
    }
}

/// Feed the line at `pos`, or the end of the input; returns whether it was the end.
pub(crate) fn advance<'s>(
    machine: &mut Machine,
    text: &'s str,
    pos: &mut usize,
    out: &mut dyn Sink<'s>,
) -> bool {
    let src = Src { text, base: 0 };
    if *pos >= text.len() {
        machine.finish(src, out);
        return true;
    }
    let end = text[*pos..].find('\n').map_or(text.len(), |n| *pos + n);
    machine.line(src, *pos, end, out);
    *pos = end + 1;
    false
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        self.next_with_span().map(|(event, _)| event)
    }
}
