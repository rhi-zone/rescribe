//! Events, and the iterator that parses on demand.

use crate::ast::*;
use crate::block::BlockParser;
use crate::inline::Source;
use crate::parse::next_line;
use crate::sink::{Close, Delimited, Leaf, Open, Sink};
use std::borrow::Cow;
use std::collections::VecDeque;

/// One step of a document, in source order.
///
/// References are not resolved: their definitions can come at any later point.
/// [`References`](crate::References) resolves them over a whole document.
#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    StartParagraph {
        attr: Attr,
    },
    EndParagraph,
    StartHeading {
        level: u8,
        attr: Attr,
    },
    EndHeading,
    StartBlockquote {
        attr: Attr,
    },
    EndBlockquote,
    /// `kind` is the preferred reading of the first marker; see [`Event::ListKind`].
    StartList {
        kind: ListKind,
        attr: Attr,
    },
    /// Replaces the kind of the open list: `i.` was taken for a roman numeral, but
    /// the item that follows shows the list to be alphabetical.
    ListKind(ListKind),
    /// A blank line that makes the open list loose, between items or between the
    /// blocks of one.
    BlankLine,
    /// Only the end of a list shows whether it was tight.
    EndList {
        tight: bool,
    },
    /// `number`: see [`ListItem::number`].
    StartListItem {
        checked: Option<bool>,
        number: Option<u32>,
    },
    EndListItem,
    StartDefinitionList {
        attr: Attr,
    },
    EndDefinitionList,
    /// Starts an item. Each has exactly one term and one description, in that
    /// order, either of which can be empty.
    StartDefinitionTerm {
        attr: Attr,
    },
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    /// For [`Writer`](crate::Writer), `fence` must be longer than any fence in the
    /// content.
    StartCodeBlock {
        language: Option<String>,
        fence: Fence,
        attr: Attr,
    },
    /// One line, including its `\n`.
    CodeBlockContent(Cow<'a, str>),
    EndCodeBlock,
    StartRawBlock {
        format: String,
        fence: Fence,
        attr: Attr,
    },
    /// One line, including its `\n`.
    RawBlockContent(Cow<'a, str>),
    EndRawBlock,
    StartDiv {
        class: Option<String>,
        colons: usize,
        attr: Attr,
    },
    EndDiv,
    StartTable {
        alignments: Vec<Alignment>,
        attr: Attr,
    },
    EndTable,
    /// Comes after the rows, as in the source.
    StartTableCaption,
    EndTableCaption,
    StartTableRow {
        separator: Option<Vec<Alignment>>,
    },
    EndTableRow,
    StartTableCell {
        alignment: Alignment,
    },
    EndTableCell,
    ThematicBreak {
        marker: ThematicMarker,
        attr: Attr,
    },
    StartFootnoteDef {
        label: String,
        attr: Attr,
    },
    EndFootnoteDef,
    LinkDef {
        label: String,
        url: String,
        attr: Attr,
    },
    /// An attribute line that no block follows directly.
    BlockAttributes {
        attr: Attr,
    },
    Text(Cow<'a, str>),
    SoftBreak,
    HardBreak,
    NonBreakingSpace,
    SmartPunct {
        kind: SmartPunct,
        braced: bool,
    },
    StartEmphasis {
        braced: bool,
        attr: Attr,
    },
    EndEmphasis,
    StartStrong {
        braced: bool,
        attr: Attr,
    },
    EndStrong,
    StartDelete {
        attr: Attr,
    },
    EndDelete,
    StartInsert {
        attr: Attr,
    },
    EndInsert,
    StartHighlight {
        attr: Attr,
    },
    EndHighlight,
    StartSubscript {
        braced: bool,
        attr: Attr,
    },
    EndSubscript,
    StartSuperscript {
        braced: bool,
        attr: Attr,
    },
    EndSuperscript,
    StartQuoted {
        kind: QuoteKind,
        braced: bool,
        attr: Attr,
    },
    EndQuoted,
    Verbatim {
        content: Cow<'a, str>,
        attr: Attr,
    },
    MathInline {
        content: Cow<'a, str>,
        attr: Attr,
    },
    MathDisplay {
        content: Cow<'a, str>,
        attr: Attr,
    },
    RawInline {
        format: String,
        content: Cow<'a, str>,
        attr: Attr,
    },
    StartLink {
        target: LinkTarget,
        attr: Attr,
    },
    EndLink,
    StartImage {
        target: LinkTarget,
        attr: Attr,
    },
    EndImage,
    StartSpan {
        bare: bool,
        attr: Attr,
    },
    EndSpan,
    FootnoteRef {
        label: String,
        attr: Attr,
    },
    Symbol {
        name: String,
        attr: Attr,
    },
    Autolink {
        url: String,
        is_email: bool,
        attr: Attr,
    },
    /// An attribute specifier attached to nothing.
    InlineAttributes {
        attr: Attr,
    },
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

/// Alias of [`OwnedEvent`].
pub type EventOwned = OwnedEvent;

fn own(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartParagraph { attr } => Event::StartParagraph { attr },
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level, attr } => Event::StartHeading { level, attr },
            Event::EndHeading => Event::EndHeading,
            Event::StartBlockquote { attr } => Event::StartBlockquote { attr },
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartList { kind, attr } => Event::StartList { kind, attr },
            Event::ListKind(kind) => Event::ListKind(kind),
            Event::BlankLine => Event::BlankLine,
            Event::EndList { tight } => Event::EndList { tight },
            Event::StartListItem { checked, number } => Event::StartListItem { checked, number },
            Event::EndListItem => Event::EndListItem,
            Event::StartDefinitionList { attr } => Event::StartDefinitionList { attr },
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm { attr } => Event::StartDefinitionTerm { attr },
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc => Event::StartDefinitionDesc,
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::StartCodeBlock {
                language,
                fence,
                attr,
            } => Event::StartCodeBlock {
                language,
                fence,
                attr,
            },
            Event::CodeBlockContent(text) => Event::CodeBlockContent(own(text)),
            Event::EndCodeBlock => Event::EndCodeBlock,
            Event::StartRawBlock {
                format,
                fence,
                attr,
            } => Event::StartRawBlock {
                format,
                fence,
                attr,
            },
            Event::RawBlockContent(text) => Event::RawBlockContent(own(text)),
            Event::EndRawBlock => Event::EndRawBlock,
            Event::StartDiv {
                class,
                colons,
                attr,
            } => Event::StartDiv {
                class,
                colons,
                attr,
            },
            Event::EndDiv => Event::EndDiv,
            Event::StartTable { alignments, attr } => Event::StartTable { alignments, attr },
            Event::EndTable => Event::EndTable,
            Event::StartTableCaption => Event::StartTableCaption,
            Event::EndTableCaption => Event::EndTableCaption,
            Event::StartTableRow { separator } => Event::StartTableRow { separator },
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell { alignment } => Event::StartTableCell { alignment },
            Event::EndTableCell => Event::EndTableCell,
            Event::ThematicBreak { marker, attr } => Event::ThematicBreak { marker, attr },
            Event::StartFootnoteDef { label, attr } => Event::StartFootnoteDef { label, attr },
            Event::EndFootnoteDef => Event::EndFootnoteDef,
            Event::LinkDef { label, url, attr } => Event::LinkDef { label, url, attr },
            Event::BlockAttributes { attr } => Event::BlockAttributes { attr },
            Event::Text(text) => Event::Text(own(text)),
            Event::SoftBreak => Event::SoftBreak,
            Event::HardBreak => Event::HardBreak,
            Event::NonBreakingSpace => Event::NonBreakingSpace,
            Event::SmartPunct { kind, braced } => Event::SmartPunct { kind, braced },
            Event::StartEmphasis { braced, attr } => Event::StartEmphasis { braced, attr },
            Event::EndEmphasis => Event::EndEmphasis,
            Event::StartStrong { braced, attr } => Event::StartStrong { braced, attr },
            Event::EndStrong => Event::EndStrong,
            Event::StartDelete { attr } => Event::StartDelete { attr },
            Event::EndDelete => Event::EndDelete,
            Event::StartInsert { attr } => Event::StartInsert { attr },
            Event::EndInsert => Event::EndInsert,
            Event::StartHighlight { attr } => Event::StartHighlight { attr },
            Event::EndHighlight => Event::EndHighlight,
            Event::StartSubscript { braced, attr } => Event::StartSubscript { braced, attr },
            Event::EndSubscript => Event::EndSubscript,
            Event::StartSuperscript { braced, attr } => Event::StartSuperscript { braced, attr },
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartQuoted { kind, braced, attr } => Event::StartQuoted { kind, braced, attr },
            Event::EndQuoted => Event::EndQuoted,
            Event::Verbatim { content, attr } => Event::Verbatim {
                content: own(content),
                attr,
            },
            Event::MathInline { content, attr } => Event::MathInline {
                content: own(content),
                attr,
            },
            Event::MathDisplay { content, attr } => Event::MathDisplay {
                content: own(content),
                attr,
            },
            Event::RawInline {
                format,
                content,
                attr,
            } => Event::RawInline {
                format,
                content: own(content),
                attr,
            },
            Event::StartLink { target, attr } => Event::StartLink { target, attr },
            Event::EndLink => Event::EndLink,
            Event::StartImage { target, attr } => Event::StartImage { target, attr },
            Event::EndImage => Event::EndImage,
            Event::StartSpan { bare, attr } => Event::StartSpan { bare, attr },
            Event::EndSpan => Event::EndSpan,
            Event::FootnoteRef { label, attr } => Event::FootnoteRef { label, attr },
            Event::Symbol { name, attr } => Event::Symbol { name, attr },
            Event::Autolink {
                url,
                is_email,
                attr,
            } => Event::Autolink {
                url,
                is_email,
                attr,
            },
            Event::InlineAttributes { attr } => Event::InlineAttributes { attr },
        }
    }
}

/// Turns what the parser reports into events, passed to a callback.
pub(crate) struct EventSink<F>(pub(crate) F);

impl<'s, F: FnMut(Event<'s>)> Sink<'s> for EventSink<F> {
    fn open(&mut self, node: Open, attr: Attr, _start: usize) {
        let event = match node {
            Open::Paragraph => Event::StartParagraph { attr },
            Open::Heading(level) => Event::StartHeading { level, attr },
            Open::Blockquote => Event::StartBlockquote { attr },
            Open::List(kind) => Event::StartList { kind, attr },
            Open::Item { checked, number } => Event::StartListItem { checked, number },
            Open::DefList => Event::StartDefinitionList { attr },
            Open::DefItem => return,
            Open::Term => Event::StartDefinitionTerm { attr },
            Open::Desc => Event::StartDefinitionDesc,
            Open::Div { class, colons } => Event::StartDiv {
                class,
                colons,
                attr,
            },
            Open::Code { language, fence } => Event::StartCodeBlock {
                language,
                fence,
                attr,
            },
            Open::Raw { format, fence } => Event::StartRawBlock {
                format,
                fence,
                attr,
            },
            Open::Footnote(label) => Event::StartFootnoteDef { label, attr },
            Open::Table(alignments) => Event::StartTable { alignments, attr },
            Open::Caption => Event::StartTableCaption,
            Open::Row(separator) => Event::StartTableRow { separator },
            Open::Cell(alignment) => Event::StartTableCell { alignment },
            Open::Delimited { kind, braced } => match kind {
                Delimited::Emphasis => Event::StartEmphasis { braced, attr },
                Delimited::Strong => Event::StartStrong { braced, attr },
                Delimited::Delete => Event::StartDelete { attr },
                Delimited::Insert => Event::StartInsert { attr },
                Delimited::Highlight => Event::StartHighlight { attr },
                Delimited::Subscript => Event::StartSubscript { braced, attr },
                Delimited::Superscript => Event::StartSuperscript { braced, attr },
                Delimited::Quoted(kind) => Event::StartQuoted { kind, braced, attr },
            },
            Open::Link(target) => Event::StartLink { target, attr },
            Open::Image(target) => Event::StartImage { target, attr },
            Open::Span { bare } => Event::StartSpan { bare, attr },
        };
        (self.0)(event);
    }

    fn close(&mut self, node: Close, _end: usize) {
        (self.0)(match node {
            Close::Paragraph => Event::EndParagraph,
            Close::Heading => Event::EndHeading,
            Close::Blockquote => Event::EndBlockquote,
            Close::List { tight } => Event::EndList { tight },
            Close::Item => Event::EndListItem,
            Close::DefList => Event::EndDefinitionList,
            Close::DefItem => return,
            Close::Term => Event::EndDefinitionTerm,
            Close::Desc => Event::EndDefinitionDesc,
            Close::Div => Event::EndDiv,
            Close::Code => Event::EndCodeBlock,
            Close::Raw => Event::EndRawBlock,
            Close::Footnote => Event::EndFootnoteDef,
            Close::Table => Event::EndTable,
            Close::Caption => Event::EndTableCaption,
            Close::Row => Event::EndTableRow,
            Close::Cell => Event::EndTableCell,
            Close::Delimited(kind) => match kind {
                Delimited::Emphasis => Event::EndEmphasis,
                Delimited::Strong => Event::EndStrong,
                Delimited::Delete => Event::EndDelete,
                Delimited::Insert => Event::EndInsert,
                Delimited::Highlight => Event::EndHighlight,
                Delimited::Subscript => Event::EndSubscript,
                Delimited::Superscript => Event::EndSuperscript,
                Delimited::Quoted(_) => Event::EndQuoted,
            },
            Close::Link => Event::EndLink,
            Close::Image => Event::EndImage,
            Close::Span => Event::EndSpan,
        });
    }

    fn leaf(&mut self, leaf: Leaf<'s>, attr: Attr, _span: Span) {
        (self.0)(match leaf {
            Leaf::ThematicBreak(marker) => Event::ThematicBreak { marker, attr },
            Leaf::LinkDef { label, url } => Event::LinkDef { label, url, attr },
            Leaf::BlockAttributes => Event::BlockAttributes { attr },
            Leaf::CodeLine(line) => Event::CodeBlockContent(line),
            Leaf::RawLine(line) => Event::RawBlockContent(line),
            Leaf::Text(text) => Event::Text(text),
            Leaf::SoftBreak => Event::SoftBreak,
            Leaf::HardBreak => Event::HardBreak,
            Leaf::NonBreakingSpace => Event::NonBreakingSpace,
            Leaf::SmartPunct(kind, braced) => Event::SmartPunct { kind, braced },
            Leaf::Verbatim(content) => Event::Verbatim { content, attr },
            Leaf::MathInline(content) => Event::MathInline { content, attr },
            Leaf::MathDisplay(content) => Event::MathDisplay { content, attr },
            Leaf::RawInline { format, content } => Event::RawInline {
                format,
                content,
                attr,
            },
            Leaf::FootnoteRef(label) => Event::FootnoteRef { label, attr },
            Leaf::Symbol(name) => Event::Symbol { name, attr },
            Leaf::Autolink { url, is_email } => Event::Autolink {
                url,
                is_email,
                attr,
            },
            Leaf::InlineAttributes => Event::InlineAttributes { attr },
        });
    }

    fn blank_line(&mut self) {
        (self.0)(Event::BlankLine);
    }

    fn list_kind(&mut self, kind: ListKind) {
        (self.0)(Event::ListKind(kind));
    }

    fn diagnostic(&mut self, _diagnostic: Diagnostic) {}
}

/// Iterator over the events of a document.
///
/// Parses only as far as the next event requires: a line at a time, and a
/// paragraph's inline content when the paragraph ends. Diagnostics are only
/// reported by `parse()`.
pub struct EventIter<'a> {
    input: Cow<'a, str>,
    pos: usize,
    parser: BlockParser,
    queue: VecDeque<Event<'a>>,
    finished: bool,
}

impl<'a> EventIter<'a> {
    pub(crate) fn new(input: Cow<'a, str>) -> Self {
        EventIter {
            input,
            pos: 0,
            parser: BlockParser::default(),
            queue: VecDeque::new(),
            finished: false,
        }
    }

    fn advance(&mut self) {
        let queue = &mut self.queue;
        let (parser, pos) = (&mut self.parser, &mut self.pos);
        self.finished = match &self.input {
            Cow::Borrowed(text) => {
                let mut sink = EventSink(|event: Event<'a>| queue.push_back(event));
                step(text, pos, parser, &mut sink)
            }
            Cow::Owned(text) => {
                let mut sink = EventSink(|event: Event<'_>| queue.push_back(event.into_owned()));
                step(text, pos, parser, &mut sink)
            }
        };
    }
}

/// Parse one line. Returns whether the document has ended.
fn step<'s, S: Sink<'s>>(
    text: &'s str,
    pos: &mut usize,
    parser: &mut BlockParser,
    sink: &mut S,
) -> bool {
    let src = Source { text, base: 0 };
    match next_line(text, *pos) {
        Some(line) => {
            parser.line(src, line, sink);
            *pos = line.next;
            false
        }
        None => {
            parser.finish(src, sink);
            true
        }
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        while self.queue.is_empty() && !self.finished {
            self.advance();
        }
        self.queue.pop_front()
    }
}
