//! Event vocabulary shared by [`events()`], the streaming parser and the writer, and the pull
//! iterator.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::{CellAlign, CodeTag, Diagnostic, ListStyle, Span};
use crate::block::Machine;
use crate::sink::{CellFormat, HeadingFormat, Sink, SpanKind, Src};

/// A streaming event. Fields mean what the AST fields of the same name mean.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
        no_toc: bool,
        html: bool,
    },
    EndHeading,
    StartList {
        style: ListStyle,
    },
    EndList,
    /// Followed by the item's inline events, then its nested blocks.
    StartListItem {
        number: Option<u32>,
        icon: Option<Cow<'a, str>>,
    },
    EndListItem,
    StartTable,
    EndTable,
    StartTableRow,
    EndTableRow,
    /// Followed by the cell's inline events or, for a multi-line cell, its blocks.
    StartTableCell {
        is_header: bool,
        align: CellAlign,
        colspan: u32,
        continues_above: bool,
    },
    EndTableCell,
    StartDefinitionList,
    EndDefinitionList,
    /// Holds one term, one description, then nested blocks.
    StartDefinitionItem {
        legacy: bool,
    },
    EndDefinitionItem,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    StartBlockquote {
        attrs: Cow<'a, str>,
    },
    EndBlockquote,
    CodeBlock {
        content: Cow<'a, str>,
        tag: CodeTag,
        attrs: Cow<'a, str>,
    },
    Literal {
        content: Cow<'a, str>,
        attrs: Cow<'a, str>,
    },
    Comment {
        content: Cow<'a, str>,
    },
    HorizontalRule {
        html: bool,
    },
    RawBlock {
        content: Cow<'a, str>,
    },

    Text(Cow<'a, str>),
    Escape {
        source: Cow<'a, str>,
        text: Cow<'a, str>,
    },
    SoftBreak,
    LineBreak {
        html: bool,
    },
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartBoldItalic,
    EndBoldItalic,
    StartStrikethrough,
    EndStrikethrough,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartUnderline,
    EndUnderline,
    StartElement {
        tag: Cow<'a, str>,
        attrs: Cow<'a, str>,
    },
    EndElement,
    /// Directly followed by `EndLink` when the source has no label (`[[url]]`).
    StartLink {
        url: Cow<'a, str>,
    },
    EndLink,
    InlineCode(Cow<'a, str>),
    BoldCode(Cow<'a, str>),
    /// `<verbatim>` or `<pre>` within text.
    Verbatim {
        content: Cow<'a, str>,
        tag: CodeTag,
        attrs: Cow<'a, str>,
    },
    Autolink {
        url: Cow<'a, str>,
        email: bool,
    },
    Image {
        url: String,
        alt: String,
        attrs: Vec<(String, String)>,
    },
    RawInline {
        content: Cow<'a, str>,
    },
    Html {
        content: Cow<'a, str>,
    },
    WikiWord {
        word: Cow<'a, str>,
    },
    Anchor {
        name: Cow<'a, str>,
    },
}

/// An event that borrows nothing.
pub type OwnedEvent = Event<'static>;

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        fn own(s: Cow<'_, str>) -> Cow<'static, str> {
            Cow::Owned(s.into_owned())
        }
        macro_rules! convert {
            ($($unit:ident)*) => {
                match self {
                    $(Event::$unit => Event::$unit,)*
                    Event::StartHeading { level, no_toc, html } => {
                        Event::StartHeading { level, no_toc, html }
                    },
                    Event::StartList { style } => Event::StartList { style },
                    Event::StartListItem { number, icon } => Event::StartListItem {
                        number,
                        icon: icon.map(own),
                    },
                    Event::StartTableCell { is_header, align, colspan, continues_above } => {
                        Event::StartTableCell { is_header, align, colspan, continues_above }
                    }
                    Event::StartDefinitionItem { legacy } => Event::StartDefinitionItem { legacy },
                    Event::StartBlockquote { attrs } => Event::StartBlockquote { attrs: own(attrs) },
                    Event::CodeBlock { content, tag, attrs } => Event::CodeBlock {
                        content: own(content),
                        tag,
                        attrs: own(attrs),
                    },
                    Event::Verbatim { content, tag, attrs } => Event::Verbatim {
                        content: own(content),
                        tag,
                        attrs: own(attrs),
                    },
                    Event::HorizontalRule { html } => Event::HorizontalRule { html },
                    Event::Literal { content, attrs } => Event::Literal {
                        content: own(content),
                        attrs: own(attrs),
                    },
                    Event::Comment { content } => Event::Comment { content: own(content) },
                    Event::RawBlock { content } => Event::RawBlock { content: own(content) },
                    Event::Text(s) => Event::Text(own(s)),
                    Event::Escape { source, text } => Event::Escape {
                        source: own(source),
                        text: own(text),
                    },
                    Event::LineBreak { html } => Event::LineBreak { html },
                    Event::StartElement { tag, attrs } => Event::StartElement {
                        tag: own(tag),
                        attrs: own(attrs),
                    },
                    Event::StartLink { url } => Event::StartLink { url: own(url) },
                    Event::InlineCode(s) => Event::InlineCode(own(s)),
                    Event::BoldCode(s) => Event::BoldCode(own(s)),
                    Event::Autolink { url, email } => Event::Autolink { url: own(url), email },
                    Event::Image { url, alt, attrs } => Event::Image { url, alt, attrs },
                    Event::RawInline { content } => Event::RawInline { content: own(content) },
                    Event::Html { content } => Event::Html { content: own(content) },
                    Event::WikiWord { word } => Event::WikiWord { word: own(word) },
                    Event::Anchor { name } => Event::Anchor { name: own(name) },
                }
            };
        }
        convert!(
            StartParagraph EndParagraph EndHeading EndList EndListItem StartTable EndTable
            StartTableRow EndTableRow EndTableCell StartDefinitionList EndDefinitionList
            EndDefinitionItem StartDefinitionTerm EndDefinitionTerm StartDefinitionDesc
            EndDefinitionDesc EndBlockquote SoftBreak StartBold EndBold StartItalic
            EndItalic StartBoldItalic EndBoldItalic StartStrikethrough EndStrikethrough
            StartSuperscript EndSuperscript StartSubscript EndSubscript StartUnderline EndUnderline
            EndElement EndLink
        )
    }
}

/// A [`Sink`] that is only interested in events.
pub(crate) trait EventSink<'a> {
    fn event(&mut self, event: Event<'a>);
}

impl<'a, T: EventSink<'a>> Sink<'a> for T {
    fn start_paragraph(&mut self) {
        self.event(Event::StartParagraph);
    }
    fn end_paragraph(&mut self, _span: Span) {
        self.event(Event::EndParagraph);
    }
    fn start_heading(&mut self, format: HeadingFormat) {
        self.event(Event::StartHeading {
            level: format.level,
            no_toc: format.no_toc,
            html: format.html,
        });
    }
    fn end_heading(&mut self, _format: HeadingFormat, _span: Span) {
        self.event(Event::EndHeading);
    }
    fn start_list(&mut self, style: ListStyle) {
        self.event(Event::StartList { style });
    }
    fn end_list(&mut self, _style: ListStyle, _span: Span) {
        self.event(Event::EndList);
    }
    fn start_list_item(&mut self, number: Option<u32>, icon: Option<Cow<'a, str>>) {
        self.event(Event::StartListItem { number, icon });
    }
    fn end_list_item(&mut self, _span: Span) {
        self.event(Event::EndListItem);
    }
    fn start_definition_list(&mut self) {
        self.event(Event::StartDefinitionList);
    }
    fn end_definition_list(&mut self, _span: Span) {
        self.event(Event::EndDefinitionList);
    }
    fn start_definition_item(&mut self, legacy: bool) {
        self.event(Event::StartDefinitionItem { legacy });
    }
    fn end_definition_item(&mut self, _span: Span) {
        self.event(Event::EndDefinitionItem);
    }
    fn start_term(&mut self) {
        self.event(Event::StartDefinitionTerm);
    }
    fn end_term(&mut self) {
        self.event(Event::EndDefinitionTerm);
    }
    fn start_description(&mut self) {
        self.event(Event::StartDefinitionDesc);
    }
    fn end_description(&mut self) {
        self.event(Event::EndDefinitionDesc);
    }
    fn start_table(&mut self) {
        self.event(Event::StartTable);
    }
    fn end_table(&mut self, _span: Span) {
        self.event(Event::EndTable);
    }
    fn start_row(&mut self) {
        self.event(Event::StartTableRow);
    }
    fn end_row(&mut self, _span: Span) {
        self.event(Event::EndTableRow);
    }
    fn start_cell(&mut self, format: CellFormat) {
        self.event(Event::StartTableCell {
            is_header: format.is_header,
            align: format.align,
            colspan: format.colspan,
            continues_above: format.continues_above,
        });
    }
    fn end_cell(&mut self, _format: CellFormat, _span: Span) {
        self.event(Event::EndTableCell);
    }
    fn start_quote(&mut self, attrs: Cow<'a, str>) {
        self.event(Event::StartBlockquote { attrs });
    }
    fn end_quote(&mut self, _span: Span) {
        self.event(Event::EndBlockquote);
    }
    fn code_block(
        &mut self,
        content: Cow<'a, str>,
        tag: CodeTag,
        attrs: Cow<'a, str>,
        _span: Span,
    ) {
        self.event(Event::CodeBlock {
            content,
            tag,
            attrs,
        });
    }
    fn literal(&mut self, content: Cow<'a, str>, attrs: Cow<'a, str>, _span: Span) {
        self.event(Event::Literal { content, attrs });
    }
    fn comment(&mut self, content: Cow<'a, str>, _span: Span) {
        self.event(Event::Comment { content });
    }
    fn rule(&mut self, html: bool, _span: Span) {
        self.event(Event::HorizontalRule { html });
    }
    fn raw_block(&mut self, content: Cow<'a, str>, _span: Span) {
        self.event(Event::RawBlock { content });
    }

    fn start_span(&mut self, kind: SpanKind) {
        self.event(match kind {
            SpanKind::Bold => Event::StartBold,
            SpanKind::Italic => Event::StartItalic,
            SpanKind::BoldItalic => Event::StartBoldItalic,
            SpanKind::Strikethrough => Event::StartStrikethrough,
            SpanKind::Superscript => Event::StartSuperscript,
            SpanKind::Subscript => Event::StartSubscript,
            SpanKind::Underline => Event::StartUnderline,
        });
    }
    fn end_span(&mut self, kind: SpanKind, _span: Span) {
        self.event(match kind {
            SpanKind::Bold => Event::EndBold,
            SpanKind::Italic => Event::EndItalic,
            SpanKind::BoldItalic => Event::EndBoldItalic,
            SpanKind::Strikethrough => Event::EndStrikethrough,
            SpanKind::Superscript => Event::EndSuperscript,
            SpanKind::Subscript => Event::EndSubscript,
            SpanKind::Underline => Event::EndUnderline,
        });
    }
    fn start_element(&mut self, tag: Cow<'a, str>, attrs: Cow<'a, str>) {
        self.event(Event::StartElement { tag, attrs });
    }
    fn end_element(&mut self, _tag: Cow<'a, str>, _attrs: Cow<'a, str>, _span: Span) {
        self.event(Event::EndElement);
    }
    fn start_link(&mut self, url: Cow<'a, str>) {
        self.event(Event::StartLink { url });
    }
    fn end_link(&mut self, _url: Cow<'a, str>, _span: Span) {
        self.event(Event::EndLink);
    }
    fn text(&mut self, text: Cow<'a, str>, _span: Span) {
        self.event(Event::Text(text));
    }
    fn escape(&mut self, source: Cow<'a, str>, text: Cow<'a, str>, _span: Span) {
        self.event(Event::Escape { source, text });
    }
    fn soft_break(&mut self, _span: Span) {
        self.event(Event::SoftBreak);
    }
    fn line_break(&mut self, html: bool, _span: Span) {
        self.event(Event::LineBreak { html });
    }
    fn code(&mut self, source: Cow<'a, str>, _span: Span) {
        self.event(Event::InlineCode(source));
    }
    fn bold_code(&mut self, source: Cow<'a, str>, _span: Span) {
        self.event(Event::BoldCode(source));
    }
    fn verbatim(&mut self, content: Cow<'a, str>, tag: CodeTag, attrs: Cow<'a, str>, _span: Span) {
        self.event(Event::Verbatim {
            content,
            tag,
            attrs,
        });
    }
    fn autolink(&mut self, url: Cow<'a, str>, email: bool, _span: Span) {
        self.event(Event::Autolink { url, email });
    }
    fn image(&mut self, url: String, alt: String, attrs: Vec<(String, String)>, _span: Span) {
        self.event(Event::Image { url, alt, attrs });
    }
    fn raw_inline(&mut self, content: Cow<'a, str>, _span: Span) {
        self.event(Event::RawInline { content });
    }
    fn html(&mut self, content: Cow<'a, str>, _span: Span) {
        self.event(Event::Html { content });
    }
    fn wiki_word(&mut self, word: Cow<'a, str>, _span: Span) {
        self.event(Event::WikiWord { word });
    }
    fn anchor(&mut self, name: Cow<'a, str>, _span: Span) {
        self.event(Event::Anchor { name });
    }

    fn diagnostic(&mut self, _diagnostic: Diagnostic) {}
}
struct Queue<'a>(VecDeque<Event<'a>>);

impl<'a> EventSink<'a> for Queue<'a> {
    fn event(&mut self, event: Event<'a>) {
        self.0.push_back(event);
    }
}

/// Pull iterator over the events of an input.
///
/// Parses one line (or one paragraph, once its end is reached) at a time; only the events of
/// that step are held.
pub struct EventIter<'a> {
    src: Src<'a>,
    machine: Machine,
    queue: Queue<'a>,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            src: Src {
                buf: input,
                base: 0,
            },
            machine: Machine::default(),
            queue: Queue(VecDeque::new()),
        }
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.queue.0.pop_front() {
                return Some(event);
            }
            if !self.machine.step(self.src, true, &mut self.queue) {
                return None;
            }
        }
    }
}

/// Iterate over the events of `input`.
pub fn events(input: &[u8]) -> EventIter<'_> {
    EventIter::new(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_and_paragraph() {
        let evs: Vec<_> = events(b"---+!! Hello\nsome *bold* text").collect();
        assert_eq!(
            evs,
            vec![
                Event::StartHeading {
                    level: 1,
                    no_toc: true,
                    html: false,
                },
                Event::Text("Hello".into()),
                Event::EndHeading,
                Event::StartParagraph,
                Event::Text("some ".into()),
                Event::StartBold,
                Event::Text("bold".into()),
                Event::EndBold,
                Event::Text(" text".into()),
                Event::EndParagraph,
            ]
        );
    }

    #[test]
    fn text_borrows_from_the_input() {
        let evs: Vec<_> = events(b"plain").collect();
        assert!(matches!(&evs[1], Event::Text(Cow::Borrowed("plain"))));
    }
}
