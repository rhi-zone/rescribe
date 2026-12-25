//! Turns the parser's output into [`Event`]s, for the two event APIs.

use crate::ast::{HtmlTag, LinkKind, Span};
use crate::events::Event;
use crate::sink::{Container, Sink, Str};

pub(crate) trait EventSink<'a> {
    fn event(&mut self, event: Event<'a>, span: Span);
}

pub(crate) struct ToEvents<S>(pub S);

impl<'a, S: EventSink<'a>> Sink<'a> for ToEvents<S> {
    fn start_paragraph(&mut self, span: Span) {
        self.0.event(Event::StartParagraph, span);
    }
    fn start_heading(&mut self, level: u8, span: Span) {
        self.0.event(Event::StartHeading { level }, span);
    }
    fn start_preformatted(&mut self, span: Span) {
        self.0.event(Event::StartPreformatted, span);
    }
    fn start_blockquote(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartBlockquote { attrs }, span);
    }
    fn start_html_block(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.0.event(Event::StartHtmlBlock { tag }, span);
    }
    fn start_list(&mut self, ordered: bool, span: Span) {
        self.0.event(Event::StartList { ordered }, span);
    }
    fn start_list_item(&mut self, span: Span) {
        self.0.event(Event::StartListItem, span);
    }
    fn start_definition_list(&mut self, span: Span) {
        self.0.event(Event::StartDefinitionList, span);
    }
    fn start_definition_term(&mut self, span: Span) {
        self.0.event(Event::StartDefinitionTerm, span);
    }
    fn start_definition_desc(&mut self, same_line: bool, span: Span) {
        self.0.event(Event::StartDefinitionDesc { same_line }, span);
    }
    fn start_table(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartTable { attrs }, span);
    }
    fn start_table_caption(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartTableCaption { attrs }, span);
    }
    fn start_table_row(&mut self, marker: bool, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartTableRow { marker, attrs }, span);
    }
    fn start_table_cell(&mut self, is_header: bool, same_line: bool, attrs: Str<'a>, span: Span) {
        let event = Event::StartTableCell {
            is_header,
            same_line,
            attrs,
        };
        self.0.event(event, span);
    }
    fn start_bold(&mut self, tag: Option<HtmlTag<'a>>, span: Span) {
        self.0.event(Event::StartBold { tag }, span);
    }
    fn start_italic(&mut self, tag: Option<HtmlTag<'a>>, span: Span) {
        self.0.event(Event::StartItalic { tag }, span);
    }
    fn start_strikeout(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.0.event(Event::StartStrikethrough { tag }, span);
    }
    fn start_underline(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartUnderline { attrs }, span);
    }
    fn start_subscript(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartSubscript { attrs }, span);
    }
    fn start_superscript(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartSuperscript { attrs }, span);
    }
    fn start_code(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.0.event(Event::StartCode { tag }, span);
    }
    fn start_html(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.0.event(Event::StartHtml { tag }, span);
    }
    fn start_link(&mut self, kind: LinkKind, target: Str<'a>, span: Span) {
        self.0.event(Event::StartLink { kind, target }, span);
    }
    fn start_image(
        &mut self,
        namespace: Str<'a>,
        target: Str<'a>,
        options: Vec<Str<'a>>,
        span: Span,
    ) {
        let event = Event::StartImage {
            namespace,
            target,
            options,
        };
        self.0.event(event, span);
    }
    fn start_footnote(&mut self, label: Str<'a>, attrs: Str<'a>, span: Span) {
        self.0.event(Event::StartFootnote { label, attrs }, span);
    }

    fn end(&mut self, container: Container, span: Span) {
        let event = match container {
            Container::Paragraph => Event::EndParagraph,
            Container::Heading => Event::EndHeading,
            Container::Preformatted => Event::EndPreformatted,
            Container::Blockquote => Event::EndBlockquote,
            Container::HtmlBlock => Event::EndHtmlBlock,
            Container::List => Event::EndList,
            Container::ListItem => Event::EndListItem,
            Container::DefinitionList => Event::EndDefinitionList,
            Container::DefinitionTerm => Event::EndDefinitionTerm,
            Container::DefinitionDesc => Event::EndDefinitionDesc,
            Container::Table => Event::EndTable,
            Container::TableCaption => Event::EndTableCaption,
            Container::TableRow => Event::EndTableRow,
            Container::TableCell => Event::EndTableCell,
            Container::Bold => Event::EndBold,
            Container::Italic => Event::EndItalic,
            Container::Strikeout => Event::EndStrikethrough,
            Container::Underline => Event::EndUnderline,
            Container::Subscript => Event::EndSubscript,
            Container::Superscript => Event::EndSuperscript,
            Container::Code => Event::EndCode,
            Container::Html => Event::EndHtml,
            Container::Image => Event::EndImage,
            Container::Footnote => Event::EndFootnote,
        };
        self.0.event(event, span);
    }
    fn end_link(&mut self, trail: Str<'a>, span: Span) {
        self.0.event(Event::EndLink { trail }, span);
    }

    fn code_block(
        &mut self,
        tag: &'static str,
        language: Option<Str<'a>>,
        attrs: Str<'a>,
        content: Str<'a>,
        span: Span,
    ) {
        let event = Event::CodeBlock {
            tag: tag.into(),
            language,
            attrs,
            content,
        };
        self.0.event(event, span);
    }
    fn pre_block(&mut self, attrs: Str<'a>, content: Str<'a>, span: Span) {
        self.0.event(Event::PreBlock { attrs, content }, span);
    }
    fn block_comment(&mut self, content: Str<'a>, span: Span) {
        self.0.event(Event::BlockComment { content }, span);
    }
    fn redirect(&mut self, target: Str<'a>, span: Span) {
        self.0.event(Event::Redirect { target }, span);
    }
    fn horizontal_rule(&mut self, tag: Option<HtmlTag<'a>>, span: Span) {
        self.0.event(Event::HorizontalRule { tag }, span);
    }

    fn text(&mut self, text: Str<'a>, span: Span) {
        self.0.event(Event::Text(text), span);
    }
    fn soft_break(&mut self, span: Span) {
        self.0.event(Event::SoftBreak, span);
    }
    fn line_break(&mut self, attrs: Str<'a>, span: Span) {
        self.0.event(Event::LineBreak { attrs }, span);
    }
    fn footnote_ref(&mut self, label: Str<'a>, attrs: Str<'a>, span: Span) {
        self.0.event(Event::FootnoteRef { label, attrs }, span);
    }
    fn math_inline(&mut self, attrs: Str<'a>, source: Str<'a>, span: Span) {
        self.0.event(Event::MathInline { attrs, source }, span);
    }
    fn template(&mut self, content: Str<'a>, span: Span) {
        self.0.event(Event::Template { content }, span);
    }
    fn nowiki(&mut self, content: Str<'a>, span: Span) {
        self.0.event(Event::Nowiki { content }, span);
    }
    fn magic_word(&mut self, word: Str<'a>, span: Span) {
        self.0.event(Event::MagicWord { word }, span);
    }
    fn inline_comment(&mut self, content: Str<'a>, span: Span) {
        self.0.event(Event::InlineComment { content }, span);
    }
    fn extension(&mut self, tag: HtmlTag<'a>, content: Option<Str<'a>>, span: Span) {
        self.0.event(Event::Extension { tag, content }, span);
    }
    fn raw_inline(&mut self, content: Str<'a>, span: Span) {
        self.0.event(Event::RawInline { content }, span);
    }
}
