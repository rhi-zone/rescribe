//! What the parser reports constructs to.
//!
//! [`TreeBuilder`](crate::tree::TreeBuilder) makes AST nodes of them, and
//! [`EventSink`] makes events of them for the event APIs.

use std::borrow::Cow;

use crate::ast::{InlineMacro, LinkForm, ParagraphForm, Span, TagForm};
use crate::events::ManEvent;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum StyleKind {
    Superscript,
    Subscript,
    Bold,
    Italic,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Display {
    /// `.nf`
    Code,
    /// `.EX`
    Example,
}

pub(crate) struct Title<'a> {
    /// Title, section, date, source, manual.
    pub fields: [Option<Cow<'a, str>>; 5],
    pub extra: Vec<Cow<'a, str>>,
}

/// Receives constructs in document order. A construct with content has a start
/// and an end, properly nested. Spans cover the whole construct.
pub(crate) trait Sink<'a> {
    fn title(&mut self, title: Title<'a>, span: Span);

    fn start_heading(&mut self, level: u8);
    fn end_heading(&mut self, span: Span);
    fn start_paragraph(&mut self, form: ParagraphForm, indent: Option<Cow<'a, str>>);
    fn end_paragraph(&mut self, span: Span);
    fn start_indented(&mut self, indent: Option<Cow<'a, str>>);
    fn end_indented(&mut self, span: Span);
    fn start_display(&mut self, kind: Display);
    fn end_display(&mut self, kind: Display, span: Span);
    fn start_synopsis(&mut self);
    fn end_synopsis(&mut self, span: Span);
    fn start_inset(&mut self, indent: Option<Cow<'a, str>>);
    fn end_inset(&mut self, span: Span);
    fn start_list(&mut self, ordered: bool);
    fn end_list(&mut self, span: Span);
    fn start_list_item(&mut self, marker: Cow<'a, str>, indent: Option<Cow<'a, str>>);
    fn end_list_item(&mut self, span: Span);
    fn start_definitions(&mut self);
    fn end_definitions(&mut self, span: Span);
    fn start_definition(&mut self, form: TagForm, indent: Option<Cow<'a, str>>);
    fn end_definition(&mut self, span: Span);
    fn start_term(&mut self);
    fn end_term(&mut self, span: Span);
    fn vertical_space(&mut self, distance: Option<Cow<'a, str>>, span: Span);
    fn rule(&mut self, span: Span);
    fn comment(&mut self, text: Cow<'a, str>, hint: bool, span: Span);
    fn raw_block(&mut self, source: Cow<'a, str>, span: Span);

    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn code(&mut self, text: Cow<'a, str>, span: Span);
    fn escape(&mut self, source: Cow<'a, str>, text: Cow<'a, str>, span: Span);
    fn start_style(&mut self, kind: StyleKind);
    fn end_style(&mut self, kind: StyleKind, span: Span);
    fn start_link(&mut self, form: LinkForm, url: Cow<'a, str>);
    fn start_trailing(&mut self);
    fn end_trailing(&mut self);
    fn end_link(&mut self, span: Span);
    fn start_macro(&mut self, name: InlineMacro);
    fn start_macro_arg(&mut self);
    fn end_macro_arg(&mut self);
    fn end_macro(&mut self, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, span: Span);
    fn line_join(&mut self, span: Span);
    fn inline_comment(&mut self, text: Cow<'a, str>, own_line: bool, span: Span);
    fn raw_inline(&mut self, source: Cow<'a, str>, span: Span);
}

/// Takes the events that an [`EventSink`] makes.
pub(crate) trait Push<'a> {
    fn push(&mut self, event: ManEvent<'a>);
}

pub(crate) struct EventSink<P>(pub P);

impl<'a, P: Push<'a>> Sink<'a> for EventSink<P> {
    fn title(&mut self, title: Title<'a>, _: Span) {
        let [title_, section, date, source, manual] = title.fields;
        self.0.push(ManEvent::Metadata {
            title: title_,
            section,
            date,
            source,
            manual,
            extra: title.extra,
        });
    }

    fn start_heading(&mut self, level: u8) {
        self.0.push(ManEvent::StartHeading { level });
    }

    fn end_heading(&mut self, _: Span) {
        self.0.push(ManEvent::EndHeading);
    }

    fn start_paragraph(&mut self, form: ParagraphForm, indent: Option<Cow<'a, str>>) {
        self.0.push(ManEvent::StartParagraph { form, indent });
    }

    fn end_paragraph(&mut self, _: Span) {
        self.0.push(ManEvent::EndParagraph);
    }

    fn start_indented(&mut self, indent: Option<Cow<'a, str>>) {
        self.0.push(ManEvent::StartIndentedParagraph { indent });
    }

    fn end_indented(&mut self, _: Span) {
        self.0.push(ManEvent::EndIndentedParagraph);
    }

    fn start_display(&mut self, kind: Display) {
        self.0.push(match kind {
            Display::Code => ManEvent::StartCodeBlock,
            Display::Example => ManEvent::StartExampleBlock,
        });
    }

    fn end_display(&mut self, kind: Display, _: Span) {
        self.0.push(match kind {
            Display::Code => ManEvent::EndCodeBlock,
            Display::Example => ManEvent::EndExampleBlock,
        });
    }

    fn start_synopsis(&mut self) {
        self.0.push(ManEvent::StartSynopsis);
    }

    fn end_synopsis(&mut self, _: Span) {
        self.0.push(ManEvent::EndSynopsis);
    }

    fn start_inset(&mut self, indent: Option<Cow<'a, str>>) {
        self.0.push(ManEvent::StartInset { indent });
    }

    fn end_inset(&mut self, _: Span) {
        self.0.push(ManEvent::EndInset);
    }

    fn start_list(&mut self, ordered: bool) {
        self.0.push(ManEvent::StartList { ordered });
    }

    fn end_list(&mut self, _: Span) {
        self.0.push(ManEvent::EndList);
    }

    fn start_list_item(&mut self, marker: Cow<'a, str>, indent: Option<Cow<'a, str>>) {
        self.0.push(ManEvent::StartListItem { marker, indent });
    }

    fn end_list_item(&mut self, _: Span) {
        self.0.push(ManEvent::EndListItem);
    }

    fn start_definitions(&mut self) {
        self.0.push(ManEvent::StartDefinitionList);
    }

    fn end_definitions(&mut self, _: Span) {
        self.0.push(ManEvent::EndDefinitionList);
    }

    fn start_definition(&mut self, form: TagForm, indent: Option<Cow<'a, str>>) {
        self.0.push(ManEvent::StartDefinitionItem { form, indent });
    }

    fn end_definition(&mut self, _: Span) {
        self.0.push(ManEvent::EndDefinitionItem);
    }

    fn start_term(&mut self) {
        self.0.push(ManEvent::StartDefinitionTerm);
    }

    fn end_term(&mut self, _: Span) {
        self.0.push(ManEvent::EndDefinitionTerm);
    }

    fn vertical_space(&mut self, distance: Option<Cow<'a, str>>, _: Span) {
        self.0.push(ManEvent::VerticalSpace { distance });
    }

    fn rule(&mut self, _: Span) {
        self.0.push(ManEvent::HorizontalRule);
    }

    fn comment(&mut self, text: Cow<'a, str>, hint: bool, _: Span) {
        self.0.push(ManEvent::Comment { text, hint });
    }

    fn raw_block(&mut self, source: Cow<'a, str>, _: Span) {
        self.0.push(ManEvent::RawBlock { source });
    }

    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        self.0.push(ManEvent::Text(text));
    }

    fn code(&mut self, text: Cow<'a, str>, _: Span) {
        self.0.push(ManEvent::Code(text));
    }

    fn escape(&mut self, source: Cow<'a, str>, text: Cow<'a, str>, _: Span) {
        self.0.push(ManEvent::Escape { source, text });
    }

    fn start_style(&mut self, kind: StyleKind) {
        self.0.push(match kind {
            StyleKind::Superscript => ManEvent::StartSuperscript,
            StyleKind::Subscript => ManEvent::StartSubscript,
            StyleKind::Bold => ManEvent::StartBold,
            StyleKind::Italic => ManEvent::StartItalic,
        });
    }

    fn end_style(&mut self, kind: StyleKind, _: Span) {
        self.0.push(match kind {
            StyleKind::Superscript => ManEvent::EndSuperscript,
            StyleKind::Subscript => ManEvent::EndSubscript,
            StyleKind::Bold => ManEvent::EndBold,
            StyleKind::Italic => ManEvent::EndItalic,
        });
    }

    fn start_link(&mut self, form: LinkForm, url: Cow<'a, str>) {
        self.0.push(ManEvent::StartLink { form, url });
    }

    fn start_trailing(&mut self) {
        self.0.push(ManEvent::StartTrailing);
    }

    fn end_trailing(&mut self) {
        self.0.push(ManEvent::EndTrailing);
    }

    fn end_link(&mut self, _: Span) {
        self.0.push(ManEvent::EndLink);
    }

    fn start_macro(&mut self, name: InlineMacro) {
        self.0.push(ManEvent::StartMacro { name });
    }

    fn start_macro_arg(&mut self) {
        self.0.push(ManEvent::StartMacroArg);
    }

    fn end_macro_arg(&mut self) {
        self.0.push(ManEvent::EndMacroArg);
    }

    fn end_macro(&mut self, _: Span) {
        self.0.push(ManEvent::EndMacro);
    }

    fn soft_break(&mut self, _: Span) {
        self.0.push(ManEvent::SoftBreak);
    }

    fn line_break(&mut self, _: Span) {
        self.0.push(ManEvent::LineBreak);
    }

    fn line_join(&mut self, _: Span) {
        self.0.push(ManEvent::LineJoin);
    }

    fn inline_comment(&mut self, text: Cow<'a, str>, own_line: bool, _: Span) {
        self.0.push(ManEvent::InlineComment { text, own_line });
    }

    fn raw_inline(&mut self, source: Cow<'a, str>, _: Span) {
        self.0.push(ManEvent::RawInline { source });
    }
}
