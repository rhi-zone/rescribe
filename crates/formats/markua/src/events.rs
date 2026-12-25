//! Pull iterator over the events of a document held in memory.

use crate::ast::{
    Alignment, Attribute, BlockForm, CodeFence, Delimiter, MathFormat, QuizItemKind, ReferenceForm,
    Span, Substitution,
};
use crate::block::{BlockParser, LineSplitter};
use crate::content::Line;
use crate::sink::{Sink, Style};
use std::borrow::Cow;
use std::collections::VecDeque;

/// One step through a Markua document. The variants correspond to the
/// [`Block`](crate::Block) and [`Inline`](crate::Inline) variants, whose
/// documentation describes their fields.
#[derive(Debug, Clone, PartialEq)]
pub enum MarkuaEvent<'a> {
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
        setext: bool,
    },
    EndHeading,
    StartBlockquote {
        form: BlockForm,
        attributes: Vec<Attribute>,
    },
    EndBlockquote,
    StartSpecialBlock {
        kind: String,
        form: BlockForm,
        attributes: Vec<Attribute>,
    },
    EndSpecialBlock,
    StartList {
        ordered: bool,
        marker: char,
    },
    EndList,
    StartListItem {
        number: Option<u32>,
    },
    EndListItem,
    /// A blank line between two items of a list, or between two children of
    /// an item. A list is loose if one occurs directly in it or in its items.
    BlankLine,
    StartDefinitionList,
    EndDefinitionList,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    StartFootnoteDefinition {
        label: String,
        endnote: bool,
    },
    EndFootnoteDefinition,
    StartTable {
        alignments: Vec<Alignment>,
    },
    EndTable,
    StartTableRow {
        header: bool,
    },
    EndTableRow,
    StartTableCell,
    EndTableCell,
    StartQuizItem {
        kind: QuizItemKind,
    },
    EndQuizItem,
    StartQuizHint,
    EndQuizHint,
    StartWrittenAnswer,
    EndWrittenAnswer,
    QuizAnswer {
        points: String,
        content: String,
    },
    CodeBlock {
        language: Option<String>,
        meta: Option<String>,
        fence: CodeFence,
        content: Cow<'a, str>,
    },
    HtmlBlock(Cow<'a, str>),
    /// Resolves the references whose label matches. It can come after them.
    LinkDefinition {
        label: String,
        url: String,
        title: Option<String>,
    },
    HorizontalRule {
        marker: char,
    },
    PageBreak,
    Directive {
        keyword: String,
        argument: String,
    },
    /// Applies to the block that starts next, if `attached`.
    BlockAttributes {
        attributes: Vec<Attribute>,
        attached: bool,
    },
    Settings {
        content: String,
    },
    MalformedBraces {
        content: String,
    },

    Text(Cow<'a, str>),
    SoftBreak,
    LineBreak {
        backslash: bool,
    },
    StartStrong {
        delimiter: Delimiter,
    },
    EndStrong,
    StartEmphasis {
        delimiter: Delimiter,
    },
    EndEmphasis,
    StartUnderline,
    EndUnderline,
    StartStrikethrough,
    EndStrikethrough,
    StartSubscript,
    EndSubscript,
    StartSuperscript,
    EndSuperscript,
    StartSpan,
    EndSpan,
    StartLink {
        url: String,
        title: Option<String>,
    },
    EndLink,
    StartImage {
        url: String,
        title: Option<String>,
    },
    EndImage,
    /// Whether this is a link depends on the document's link definitions,
    /// which can come later; see [`Inline::Reference`](crate::Inline).
    StartReference {
        label: String,
        form: ReferenceForm,
        image: bool,
    },
    EndReference,
    InlineCode(Cow<'a, str>),
    Math {
        content: String,
        format: MathFormat,
    },
    Autolink {
        url: String,
        email: bool,
    },
    FootnoteRef {
        label: String,
        endnote: bool,
    },
    /// Applies to the inline that ended last.
    InlineAttributes {
        attributes: Vec<Attribute>,
    },
    Emoji {
        name: String,
    },
    Blank {
        length: usize,
    },
    Substitution(Substitution),
    InlineHtml(Cow<'a, str>),
}

/// An event that borrows nothing.
pub type OwnedMarkuaEvent = MarkuaEvent<'static>;

impl<'a> MarkuaEvent<'a> {
    pub fn into_owned(self) -> OwnedMarkuaEvent {
        self.map_text(|text| Cow::Owned(text.into_owned()))
    }

    /// Replace the borrowed text, if the event has any.
    fn map_text<'b>(self, f: impl FnOnce(Cow<'a, str>) -> Cow<'b, str>) -> MarkuaEvent<'b> {
        use MarkuaEvent::*;
        match self {
            Text(text) => Text(f(text)),
            InlineCode(text) => InlineCode(f(text)),
            InlineHtml(text) => InlineHtml(f(text)),
            HtmlBlock(text) => HtmlBlock(f(text)),
            CodeBlock {
                language,
                meta,
                fence,
                content,
            } => CodeBlock {
                language,
                meta,
                fence,
                content: f(content),
            },
            StartParagraph => StartParagraph,
            EndParagraph => EndParagraph,
            StartHeading { level, setext } => StartHeading { level, setext },
            EndHeading => EndHeading,
            StartBlockquote { form, attributes } => StartBlockquote { form, attributes },
            EndBlockquote => EndBlockquote,
            StartSpecialBlock {
                kind,
                form,
                attributes,
            } => StartSpecialBlock {
                kind,
                form,
                attributes,
            },
            EndSpecialBlock => EndSpecialBlock,
            StartList { ordered, marker } => StartList { ordered, marker },
            EndList => EndList,
            StartListItem { number } => StartListItem { number },
            EndListItem => EndListItem,
            BlankLine => BlankLine,
            StartDefinitionList => StartDefinitionList,
            EndDefinitionList => EndDefinitionList,
            StartDefinitionTerm => StartDefinitionTerm,
            EndDefinitionTerm => EndDefinitionTerm,
            StartDefinitionDesc => StartDefinitionDesc,
            EndDefinitionDesc => EndDefinitionDesc,
            StartFootnoteDefinition { label, endnote } => {
                StartFootnoteDefinition { label, endnote }
            }
            EndFootnoteDefinition => EndFootnoteDefinition,
            StartTable { alignments } => StartTable { alignments },
            EndTable => EndTable,
            StartTableRow { header } => StartTableRow { header },
            EndTableRow => EndTableRow,
            StartTableCell => StartTableCell,
            EndTableCell => EndTableCell,
            StartQuizItem { kind } => StartQuizItem { kind },
            EndQuizItem => EndQuizItem,
            StartQuizHint => StartQuizHint,
            EndQuizHint => EndQuizHint,
            StartWrittenAnswer => StartWrittenAnswer,
            EndWrittenAnswer => EndWrittenAnswer,
            QuizAnswer { points, content } => QuizAnswer { points, content },
            LinkDefinition { label, url, title } => LinkDefinition { label, url, title },
            HorizontalRule { marker } => HorizontalRule { marker },
            PageBreak => PageBreak,
            Directive { keyword, argument } => Directive { keyword, argument },
            BlockAttributes {
                attributes,
                attached,
            } => BlockAttributes {
                attributes,
                attached,
            },
            Settings { content } => Settings { content },
            MalformedBraces { content } => MalformedBraces { content },
            SoftBreak => SoftBreak,
            LineBreak { backslash } => LineBreak { backslash },
            StartStrong { delimiter } => StartStrong { delimiter },
            EndStrong => EndStrong,
            StartEmphasis { delimiter } => StartEmphasis { delimiter },
            EndEmphasis => EndEmphasis,
            StartUnderline => StartUnderline,
            EndUnderline => EndUnderline,
            StartStrikethrough => StartStrikethrough,
            EndStrikethrough => EndStrikethrough,
            StartSubscript => StartSubscript,
            EndSubscript => EndSubscript,
            StartSuperscript => StartSuperscript,
            EndSuperscript => EndSuperscript,
            StartSpan => StartSpan,
            EndSpan => EndSpan,
            StartLink { url, title } => StartLink { url, title },
            EndLink => EndLink,
            StartImage { url, title } => StartImage { url, title },
            EndImage => EndImage,
            StartReference { label, form, image } => StartReference { label, form, image },
            EndReference => EndReference,
            Math { content, format } => Math { content, format },
            Autolink { url, email } => Autolink { url, email },
            FootnoteRef { label, endnote } => FootnoteRef { label, endnote },
            InlineAttributes { attributes } => InlineAttributes { attributes },
            Emoji { name } => Emoji { name },
            Blank { length } => Blank { length },
            Substitution(s) => Substitution(s),
        }
    }
}

/// Iterator over the events of a document, from [`events_str`] or
/// [`Events::events`](rescribe_format_api::Events::events).
///
/// It parses one line at a time, so it holds the unfinished leaf block (a
/// paragraph's text, a code block's lines) and the events of the block that
/// ended last.
pub struct EventIter<'a> {
    input: &'a [u8],
    lines: LineSplitter,
    /// `None` once the end of the input has been parsed.
    parser: Option<BlockParser>,
    queue: Events<Queue<'a>>,
}

struct Queue<'a> {
    input: &'a [u8],
    events: VecDeque<MarkuaEvent<'a>>,
}

/// Takes finished events. The spans of `Start*` events of containers whose end
/// is not known yet are empty.
pub(crate) trait EventSink {
    fn event(&mut self, event: MarkuaEvent<'_>, span: Span);
}

impl EventSink for Queue<'_> {
    fn event(&mut self, event: MarkuaEvent<'_>, span: Span) {
        let input = self.input;
        // Text that the source has verbatim lies in the middle of its span,
        // between delimiters of equal length.
        self.events.push_back(event.map_text(|text| {
            let len = text.len();
            (span.end - span.start)
                .checked_sub(len)
                .map(|extra| span.start + extra / 2)
                .and_then(|start| input.get(start..start + len))
                .filter(|source| *source == text.as_bytes())
                .and_then(|source| std::str::from_utf8(source).ok())
                .map_or_else(|| Cow::Owned(text.into_owned()), Cow::Borrowed)
        }));
    }
}

impl<'a> EventIter<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        EventIter {
            input,
            lines: LineSplitter::default(),
            parser: Some(BlockParser::default()),
            queue: Events(Queue {
                input,
                events: VecDeque::new(),
            }),
        }
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = MarkuaEvent<'a>;

    fn next(&mut self) -> Option<MarkuaEvent<'a>> {
        loop {
            if let Some(event) = self.queue.0.events.pop_front() {
                return Some(event);
            }
            let parser = self.parser.as_mut()?;
            match self.lines.next(self.input) {
                Some((bytes, start)) => parser.line(&Line::new(bytes, start), &mut self.queue),
                None => {
                    parser.finish(&mut self.queue);
                    self.parser = None;
                }
            }
        }
    }
}

/// The events of `input`; like
/// [`Events::events`](rescribe_format_api::Events::events), for a string.
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter::new(input.as_bytes())
}

/// Makes an event of every construct.
pub(crate) struct Events<S>(pub S);

macro_rules! end_events {
    ($($method:ident $event:ident)*) => {
        $(fn $method(&mut self, span: Span) {
            self.0.event(MarkuaEvent::$event, span);
        })*
    };
}

impl<S: EventSink> Sink for Events<S> {
    end_events! {
        end_paragraph EndParagraph
        end_heading EndHeading
        end_blockquote EndBlockquote
        end_special_block EndSpecialBlock
        end_list EndList
        end_list_item EndListItem
        end_definition_list EndDefinitionList
        end_definition_term EndDefinitionTerm
        end_definition EndDefinitionDesc
        end_footnote_definition EndFootnoteDefinition
        end_table EndTable
        end_table_row EndTableRow
        end_table_cell EndTableCell
        end_quiz_item EndQuizItem
        end_quiz_hint EndQuizHint
        end_written_answer EndWrittenAnswer
        end_span EndSpan
        end_link EndLink
        end_image EndImage
        end_reference EndReference
        start_paragraph StartParagraph
        start_definition_term StartDefinitionTerm
        start_table_cell StartTableCell
        start_span StartSpan
        soft_break SoftBreak
        page_break PageBreak
    }

    fn start_heading(&mut self, level: u8, setext: bool, span: Span) {
        self.0
            .event(MarkuaEvent::StartHeading { level, setext }, span);
    }

    fn start_blockquote(&mut self, form: BlockForm, attributes: Vec<Attribute>, at: usize) {
        self.0.event(
            MarkuaEvent::StartBlockquote { form, attributes },
            Span::new(at, at),
        );
    }

    fn start_special_block(
        &mut self,
        name: &str,
        form: BlockForm,
        attributes: Vec<Attribute>,
        at: usize,
    ) {
        let event = MarkuaEvent::StartSpecialBlock {
            kind: name.to_string(),
            form,
            attributes,
        };
        self.0.event(event, Span::new(at, at));
    }

    fn start_list(&mut self, ordered: bool, marker: char, at: usize) {
        self.0.event(
            MarkuaEvent::StartList { ordered, marker },
            Span::new(at, at),
        );
    }

    fn start_list_item(&mut self, number: Option<u32>, at: usize) {
        self.0
            .event(MarkuaEvent::StartListItem { number }, Span::new(at, at));
    }

    fn blank_line(&mut self) {
        self.0.event(MarkuaEvent::BlankLine, Span::NONE);
    }

    fn start_definition_list(&mut self, at: usize) {
        self.0
            .event(MarkuaEvent::StartDefinitionList, Span::new(at, at));
    }

    fn start_definition(&mut self, at: usize) {
        self.0
            .event(MarkuaEvent::StartDefinitionDesc, Span::new(at, at));
    }

    fn start_footnote_definition(&mut self, label: &str, endnote: bool, at: usize) {
        let label = label.to_string();
        self.0.event(
            MarkuaEvent::StartFootnoteDefinition { label, endnote },
            Span::new(at, at),
        );
    }

    fn start_table(&mut self, alignments: Vec<Alignment>, at: usize) {
        self.0
            .event(MarkuaEvent::StartTable { alignments }, Span::new(at, at));
    }

    fn start_table_row(&mut self, header: bool, span: Span) {
        self.0.event(MarkuaEvent::StartTableRow { header }, span);
    }

    fn start_quiz_item(&mut self, kind: QuizItemKind, span: Span) {
        self.0.event(MarkuaEvent::StartQuizItem { kind }, span);
    }

    fn start_quiz_hint(&mut self, at: usize) {
        self.0.event(MarkuaEvent::StartQuizHint, Span::new(at, at));
    }

    fn start_written_answer(&mut self, at: usize) {
        self.0
            .event(MarkuaEvent::StartWrittenAnswer, Span::new(at, at));
    }

    fn quiz_answer(&mut self, points: String, content: &str, span: Span) {
        let content = content.to_string();
        self.0
            .event(MarkuaEvent::QuizAnswer { points, content }, span);
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        meta: Option<String>,
        fence: CodeFence,
        content: &str,
        span: Span,
    ) {
        let event = MarkuaEvent::CodeBlock {
            language,
            meta,
            fence,
            content: content.into(),
        };
        self.0.event(event, span);
    }

    fn html_block(&mut self, content: &str, span: Span) {
        self.0.event(MarkuaEvent::HtmlBlock(content.into()), span);
    }

    fn link_definition(&mut self, label: String, url: String, title: Option<String>, span: Span) {
        self.0
            .event(MarkuaEvent::LinkDefinition { label, url, title }, span);
    }

    fn horizontal_rule(&mut self, marker: char, span: Span) {
        self.0.event(MarkuaEvent::HorizontalRule { marker }, span);
    }

    fn directive(&mut self, keyword: &str, argument: &str, span: Span) {
        let event = MarkuaEvent::Directive {
            keyword: keyword.to_string(),
            argument: argument.to_string(),
        };
        self.0.event(event, span);
    }

    fn malformed_braces(&mut self, content: &str, span: Span) {
        let content = content.to_string();
        self.0.event(MarkuaEvent::MalformedBraces { content }, span);
    }

    fn block_attributes(&mut self, attributes: Vec<Attribute>, attached: bool, span: Span) {
        let event = MarkuaEvent::BlockAttributes {
            attributes,
            attached,
        };
        self.0.event(event, span);
    }

    fn settings(&mut self, content: String, span: Span) {
        self.0.event(MarkuaEvent::Settings { content }, span);
    }

    fn text(&mut self, text: Cow<'_, str>, span: Span) {
        self.0.event(MarkuaEvent::Text(text), span);
    }

    fn line_break(&mut self, backslash: bool, span: Span) {
        self.0.event(MarkuaEvent::LineBreak { backslash }, span);
    }

    fn start_style(&mut self, style: Style, span: Span) {
        let event = match style {
            Style::Strong(delimiter) => MarkuaEvent::StartStrong { delimiter },
            Style::Emphasis(delimiter) => MarkuaEvent::StartEmphasis { delimiter },
            Style::Underline => MarkuaEvent::StartUnderline,
            Style::Strikethrough => MarkuaEvent::StartStrikethrough,
            Style::Subscript => MarkuaEvent::StartSubscript,
            Style::Superscript => MarkuaEvent::StartSuperscript,
        };
        self.0.event(event, span);
    }

    fn end_style(&mut self, style: Style, span: Span) {
        let event = match style {
            Style::Strong(_) => MarkuaEvent::EndStrong,
            Style::Emphasis(_) => MarkuaEvent::EndEmphasis,
            Style::Underline => MarkuaEvent::EndUnderline,
            Style::Strikethrough => MarkuaEvent::EndStrikethrough,
            Style::Subscript => MarkuaEvent::EndSubscript,
            Style::Superscript => MarkuaEvent::EndSuperscript,
        };
        self.0.event(event, span);
    }

    fn start_link(&mut self, url: String, title: Option<String>, span: Span) {
        self.0.event(MarkuaEvent::StartLink { url, title }, span);
    }

    fn start_image(&mut self, url: String, title: Option<String>, span: Span) {
        self.0.event(MarkuaEvent::StartImage { url, title }, span);
    }

    fn start_reference(&mut self, label: String, form: ReferenceForm, image: bool, span: Span) {
        self.0
            .event(MarkuaEvent::StartReference { label, form, image }, span);
    }

    fn code(&mut self, content: String, span: Span) {
        self.0.event(MarkuaEvent::InlineCode(content.into()), span);
    }

    fn math(&mut self, content: String, format: MathFormat, span: Span) {
        self.0.event(MarkuaEvent::Math { content, format }, span);
    }

    fn autolink(&mut self, url: String, email: bool, span: Span) {
        self.0.event(MarkuaEvent::Autolink { url, email }, span);
    }

    fn footnote_ref(&mut self, label: String, endnote: bool, span: Span) {
        self.0
            .event(MarkuaEvent::FootnoteRef { label, endnote }, span);
    }

    fn inline_attributes(&mut self, attributes: Vec<Attribute>, span: Span) {
        self.0
            .event(MarkuaEvent::InlineAttributes { attributes }, span);
    }

    fn emoji(&mut self, name: String, span: Span) {
        self.0.event(MarkuaEvent::Emoji { name }, span);
    }

    fn blank(&mut self, length: usize, span: Span) {
        self.0.event(MarkuaEvent::Blank { length }, span);
    }

    fn substitution(&mut self, substitution: Substitution, span: Span) {
        self.0.event(MarkuaEvent::Substitution(substitution), span);
    }

    fn html(&mut self, content: String, span: Span) {
        self.0.event(MarkuaEvent::InlineHtml(content.into()), span);
    }
}
