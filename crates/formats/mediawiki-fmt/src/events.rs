//! Events, and the pull iterator over those of a document.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;

use crate::ast::{HtmlTag, LinkKind};
#[cfg(feature = "reader-streaming")]
use crate::{
    ast::Span,
    block::Parser,
    event_sink::{EventSink, ToEvents},
    lex::Src,
};

/// A streaming event. Fields mean what they do in the corresponding
/// [`Block`](crate::Block) or [`Inline`](crate::Inline).
///
/// Table cells, list items and definition list items contain blocks; captions,
/// footnotes and the other inline containers contain inlines.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    // Blocks.
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
    },
    EndHeading,
    StartPreformatted,
    EndPreformatted,
    StartBlockquote {
        attrs: Cow<'a, str>,
    },
    EndBlockquote,
    StartHtmlBlock {
        tag: HtmlTag<'a>,
    },
    EndHtmlBlock,
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem,
    EndListItem,
    StartDefinitionList,
    EndDefinitionList,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc {
        same_line: bool,
    },
    EndDefinitionDesc,
    CodeBlock {
        tag: Cow<'a, str>,
        language: Option<Cow<'a, str>>,
        attrs: Cow<'a, str>,
        content: Cow<'a, str>,
    },
    PreBlock {
        attrs: Cow<'a, str>,
        content: Cow<'a, str>,
    },
    BlockComment {
        content: Cow<'a, str>,
    },
    Redirect {
        target: Cow<'a, str>,
    },
    RawBlock {
        content: Cow<'a, str>,
    },
    HorizontalRule {
        tag: Option<HtmlTag<'a>>,
    },
    StartTable {
        attrs: Cow<'a, str>,
    },
    EndTable,
    /// Between rows, wherever the source has it.
    StartTableCaption {
        attrs: Cow<'a, str>,
    },
    EndTableCaption,
    StartTableRow {
        marker: bool,
        attrs: Cow<'a, str>,
    },
    EndTableRow,
    StartTableCell {
        is_header: bool,
        same_line: bool,
        attrs: Cow<'a, str>,
    },
    EndTableCell,
    // Inlines.
    Text(Cow<'a, str>),
    SoftBreak,
    LineBreak {
        attrs: Cow<'a, str>,
    },
    StartBold {
        tag: Option<HtmlTag<'a>>,
    },
    EndBold,
    StartItalic {
        tag: Option<HtmlTag<'a>>,
    },
    EndItalic,
    StartStrikethrough {
        tag: HtmlTag<'a>,
    },
    EndStrikethrough,
    StartUnderline {
        attrs: Cow<'a, str>,
    },
    EndUnderline,
    StartSubscript {
        attrs: Cow<'a, str>,
    },
    EndSubscript,
    StartSuperscript {
        attrs: Cow<'a, str>,
    },
    EndSuperscript,
    StartCode {
        tag: HtmlTag<'a>,
    },
    EndCode,
    StartHtml {
        tag: HtmlTag<'a>,
    },
    EndHtml,
    StartLink {
        kind: LinkKind,
        target: Cow<'a, str>,
    },
    EndLink {
        trail: Cow<'a, str>,
    },
    /// The events up to `EndImage` are the caption.
    StartImage {
        namespace: Cow<'a, str>,
        target: Cow<'a, str>,
        options: Vec<Cow<'a, str>>,
    },
    EndImage,
    /// `<ref>` with content.
    StartFootnote {
        label: Cow<'a, str>,
        attrs: Cow<'a, str>,
    },
    EndFootnote,
    /// Self-closing `<ref name="..."/>`.
    FootnoteRef {
        label: Cow<'a, str>,
        attrs: Cow<'a, str>,
    },
    MathInline {
        attrs: Cow<'a, str>,
        source: Cow<'a, str>,
    },
    Template {
        content: Cow<'a, str>,
    },
    Nowiki {
        content: Cow<'a, str>,
    },
    MagicWord {
        word: Cow<'a, str>,
    },
    InlineComment {
        content: Cow<'a, str>,
    },
    Extension {
        tag: HtmlTag<'a>,
        content: Option<Cow<'a, str>>,
    },
    RawInline {
        content: Cow<'a, str>,
    },
}

/// An event that borrows nothing from the input.
pub type OwnedEvent = Event<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level } => Event::StartHeading { level },
            Event::EndHeading => Event::EndHeading,
            Event::StartPreformatted => Event::StartPreformatted,
            Event::EndPreformatted => Event::EndPreformatted,
            Event::StartBlockquote { attrs } => Event::StartBlockquote { attrs: own(attrs) },
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartHtmlBlock { tag } => Event::StartHtmlBlock {
                tag: tag.into_owned(),
            },
            Event::EndHtmlBlock => Event::EndHtmlBlock,
            Event::StartList { ordered } => Event::StartList { ordered },
            Event::EndList => Event::EndList,
            Event::StartListItem => Event::StartListItem,
            Event::EndListItem => Event::EndListItem,
            Event::StartDefinitionList => Event::StartDefinitionList,
            Event::EndDefinitionList => Event::EndDefinitionList,
            Event::StartDefinitionTerm => Event::StartDefinitionTerm,
            Event::EndDefinitionTerm => Event::EndDefinitionTerm,
            Event::StartDefinitionDesc { same_line } => Event::StartDefinitionDesc { same_line },
            Event::EndDefinitionDesc => Event::EndDefinitionDesc,
            Event::CodeBlock {
                tag,
                language,
                attrs,
                content,
            } => Event::CodeBlock {
                tag: own(tag),
                language: language.map(own),
                attrs: own(attrs),
                content: own(content),
            },
            Event::PreBlock { attrs, content } => Event::PreBlock {
                attrs: own(attrs),
                content: own(content),
            },
            Event::BlockComment { content } => Event::BlockComment {
                content: own(content),
            },
            Event::Redirect { target } => Event::Redirect {
                target: own(target),
            },
            Event::RawBlock { content } => Event::RawBlock {
                content: own(content),
            },
            Event::HorizontalRule { tag } => Event::HorizontalRule {
                tag: tag.map(HtmlTag::into_owned),
            },
            Event::StartTable { attrs } => Event::StartTable { attrs: own(attrs) },
            Event::EndTable => Event::EndTable,
            Event::StartTableCaption { attrs } => Event::StartTableCaption { attrs: own(attrs) },
            Event::EndTableCaption => Event::EndTableCaption,
            Event::StartTableRow { marker, attrs } => Event::StartTableRow {
                marker,
                attrs: own(attrs),
            },
            Event::EndTableRow => Event::EndTableRow,
            Event::StartTableCell {
                is_header,
                same_line,
                attrs,
            } => Event::StartTableCell {
                is_header,
                same_line,
                attrs: own(attrs),
            },
            Event::EndTableCell => Event::EndTableCell,
            Event::Text(s) => Event::Text(own(s)),
            Event::SoftBreak => Event::SoftBreak,
            Event::LineBreak { attrs } => Event::LineBreak { attrs: own(attrs) },
            Event::StartBold { tag } => Event::StartBold {
                tag: tag.map(HtmlTag::into_owned),
            },
            Event::EndBold => Event::EndBold,
            Event::StartItalic { tag } => Event::StartItalic {
                tag: tag.map(HtmlTag::into_owned),
            },
            Event::EndItalic => Event::EndItalic,
            Event::StartStrikethrough { tag } => Event::StartStrikethrough {
                tag: tag.into_owned(),
            },
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartUnderline { attrs } => Event::StartUnderline { attrs: own(attrs) },
            Event::EndUnderline => Event::EndUnderline,
            Event::StartSubscript { attrs } => Event::StartSubscript { attrs: own(attrs) },
            Event::EndSubscript => Event::EndSubscript,
            Event::StartSuperscript { attrs } => Event::StartSuperscript { attrs: own(attrs) },
            Event::EndSuperscript => Event::EndSuperscript,
            Event::StartCode { tag } => Event::StartCode {
                tag: tag.into_owned(),
            },
            Event::EndCode => Event::EndCode,
            Event::StartHtml { tag } => Event::StartHtml {
                tag: tag.into_owned(),
            },
            Event::EndHtml => Event::EndHtml,
            Event::StartLink { kind, target } => Event::StartLink {
                kind,
                target: own(target),
            },
            Event::EndLink { trail } => Event::EndLink { trail: own(trail) },
            Event::StartImage {
                namespace,
                target,
                options,
            } => Event::StartImage {
                namespace: own(namespace),
                target: own(target),
                options: options.into_iter().map(own).collect(),
            },
            Event::EndImage => Event::EndImage,
            Event::StartFootnote { label, attrs } => Event::StartFootnote {
                label: own(label),
                attrs: own(attrs),
            },
            Event::EndFootnote => Event::EndFootnote,
            Event::FootnoteRef { label, attrs } => Event::FootnoteRef {
                label: own(label),
                attrs: own(attrs),
            },
            Event::MathInline { attrs, source } => Event::MathInline {
                attrs: own(attrs),
                source: own(source),
            },
            Event::Template { content } => Event::Template {
                content: own(content),
            },
            Event::Nowiki { content } => Event::Nowiki {
                content: own(content),
            },
            Event::MagicWord { word } => Event::MagicWord { word: own(word) },
            Event::InlineComment { content } => Event::InlineComment {
                content: own(content),
            },
            Event::Extension { tag, content } => Event::Extension {
                tag: tag.into_owned(),
                content: content.map(own),
            },
            Event::RawInline { content } => Event::RawInline {
                content: own(content),
            },
        }
    }
}

/// Iterator over the events of an in-memory document.
///
/// Holds the parser itself and advances it one line at a time, so it queues at
/// most the events of one leaf block. A `{{` or extension tag without a closer
/// is the exception: MediaWiki treats it as text only because no closer follows
/// anywhere, so the rest of the input is scanned before the lines after it are
/// parsed.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    src: Src<'a>,
    len: usize,
    parser: Parser,
    queue: ToEvents<Queue<'a>>,
    span: Span,
}

#[cfg(feature = "reader-streaming")]
#[derive(Default)]
struct Queue<'a>(VecDeque<(Event<'a>, Span)>);

#[cfg(feature = "reader-streaming")]
impl<'a> EventSink<'a> for Queue<'a> {
    fn event(&mut self, event: Event<'a>, span: Span) {
        self.0.push_back((event, span));
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            src: Src::new(input, 0),
            len: input.len(),
            parser: Parser::default(),
            queue: ToEvents(Queue::default()),
            span: Span::NONE,
        }
    }

    /// The source range of the event `next` returned last: the whole construct
    /// for a leaf, the opening delimiter for a `Start*` event, the closing one
    /// for an `End*` event. Delimiters the source leaves out have empty ranges.
    pub fn span(&self) -> Span {
        self.span
    }
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some((event, span)) = self.queue.0.0.pop_front() {
                self.span = span;
                return Some(event);
            }
            if !self.parser.step(self.src, self.len, true, &mut self.queue) {
                return None;
            }
        }
    }
}

/// Iterate over the events of `input`.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &str) -> EventIter<'_> {
    EventIter::new(input.as_bytes())
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    #[test]
    fn events_borrow_plain_text() {
        let evs: Vec<_> = events("Hello world").collect();
        assert_eq!(
            evs,
            [
                Event::StartParagraph,
                Event::Text(Cow::Borrowed("Hello world")),
                Event::EndParagraph
            ]
        );
        assert!(matches!(evs[1], Event::Text(Cow::Borrowed(_))));
    }

    #[test]
    fn events_table() {
        let evs: Vec<_> = events("{|\n! Name\n|-\n| Alice\n|}").collect();
        let cells: Vec<bool> = evs
            .iter()
            .filter_map(|e| match e {
                Event::StartTableCell { is_header, .. } => Some(*is_header),
                _ => None,
            })
            .collect();
        assert_eq!(cells, [true, false]);
        assert_eq!(evs.last(), Some(&Event::EndTable));
    }

    #[test]
    fn span_follows_next() {
        let mut it = events("a [[b]]c");
        assert!(it.any(|e| matches!(e, Event::StartLink { .. })));
        assert_eq!(it.span(), Span::new(2, 5));
    }
}
