//! What the parser reports, construct by construct.

use std::borrow::Cow;

use rescribe_format_api::Span;

use crate::ast::{ContainerKind, Fold, HeadingNumbering, Params, RowDelimiter};
use crate::events::Event;

/// Delimiters that open and close with the same characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delimiter {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Box,
    Center,
    /// Opens with `~~color:`.
    Color,
}

impl Delimiter {
    pub(crate) const COUNT: usize = 7;

    pub(crate) fn marker(self) -> &'static str {
        match self {
            Delimiter::Bold => "__",
            Delimiter::Italic => "''",
            Delimiter::Underline => "===",
            Delimiter::Strikethrough => "--",
            Delimiter::Box => "^",
            Delimiter::Center => "::",
            Delimiter::Color => "~~",
        }
    }

    /// Boxes and colored text may contain line breaks; Tiki matches the
    /// others within a line.
    pub(crate) fn spans_lines(self) -> bool {
        matches!(self, Delimiter::Box | Delimiter::Color)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Script {
    Super,
    Sub,
}

/// A construct that has content, when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Paragraph,
    Heading,
    TitleBar,
    Blockquote,
    Container,
    List,
    ListItem,
    DefinitionList,
    DefinitionItem,
    DefinitionTerm,
    DefinitionDesc,
    Table,
    TableRow,
    TableCell,
    Delimited(Delimiter),
    Script(Script),
    Link,
    WikiLink,
}

/// Receives the parser's output: the start and the end of constructs that
/// have content, and the others as a whole.
///
/// The span given to a `start_*` method begins where the construct begins,
/// and the one given to `end` ends where the construct ends.
pub(crate) trait Sink<'a> {
    fn diagnostic(&mut self, _code: &'static str, _message: &str, _span: Span) {}

    fn end(&mut self, construct: End, span: Span);

    fn start_paragraph(&mut self, span: Span);
    fn start_heading(
        &mut self,
        level: u8,
        fold: Option<Fold>,
        numbering: HeadingNumbering,
        span: Span,
    );
    fn start_title_bar(&mut self, span: Span);
    fn start_blockquote(&mut self, params: Params, span: Span);
    fn start_container(&mut self, kind: ContainerKind, params: Params, span: Span);
    fn start_list(&mut self, ordered: bool, span: Span);
    fn start_list_item(&mut self, implicit: bool, fold: Option<Fold>, span: Span);
    fn start_definition_list(&mut self, span: Span);
    fn start_definition_item(&mut self, span: Span);
    fn start_definition_term(&mut self, span: Span);
    fn start_definition_desc(&mut self, span: Span);
    fn start_table(&mut self, span: Span);
    fn start_table_row(&mut self, delimiter: RowDelimiter, span: Span);
    fn start_table_cell(&mut self, span: Span);
    fn code_block(&mut self, params: Params, content: &'a str, span: Span);
    fn preformatted(&mut self, wiki: bool, content: &'a str, span: Span);
    fn horizontal_rule(&mut self, width: usize, span: Span);
    fn page_break(&mut self, span: Span);

    /// Not called for [`Delimiter::Color`].
    fn start_delimited(&mut self, delimiter: Delimiter, span: Span);
    fn start_color(&mut self, foreground: &'a str, background: Option<&'a str>, span: Span);
    fn start_script(&mut self, script: Script, span: Span);
    fn start_link(&mut self, url: Cow<'a, str>, relation: Option<Cow<'a, str>>, span: Span);
    fn start_wiki_link(
        &mut self,
        page: Cow<'a, str>,
        anchor: Option<Cow<'a, str>>,
        relation: Option<&'a str>,
        span: Span,
    );
    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, span: Span);
    fn inline_code(&mut self, content: Cow<'a, str>, span: Span);
    fn image(&mut self, url: String, alt: String, params: Params, span: Span);
    fn nowiki(&mut self, content: &'a str, span: Span);
    fn inline_preformatted(&mut self, wiki: bool, content: &'a str, span: Span);
    fn comment(&mut self, html: bool, content: &'a str, span: Span);
    fn char_ref(&mut self, source: &'a str, ch: char, span: Span);
    fn plugin(&mut self, name: &'a str, args: &'a str, body: Option<&'a str>, span: Span);
}

/// Takes the parser's output as events.
pub(crate) trait Receive<'a> {
    fn receive(&mut self, event: Event<'a>);
}

/// Makes an [`Event`] of everything the parser reports.
pub(crate) struct EventSink<R>(pub(crate) R);

impl<'a, R: Receive<'a>> Sink<'a> for EventSink<R> {
    fn end(&mut self, construct: End, _: Span) {
        self.0.receive(match construct {
            End::Paragraph => Event::EndParagraph,
            End::Heading => Event::EndHeading,
            End::TitleBar => Event::EndTitleBar,
            End::Blockquote => Event::EndBlockquote,
            End::Container => Event::EndContainer,
            End::List => Event::EndList,
            End::ListItem => Event::EndListItem,
            End::DefinitionList => Event::EndDefinitionList,
            End::DefinitionItem => Event::EndDefinitionItem,
            End::DefinitionTerm => Event::EndDefinitionTerm,
            End::DefinitionDesc => Event::EndDefinitionDesc,
            End::Table => Event::EndTable,
            End::TableRow => Event::EndTableRow,
            End::TableCell => Event::EndTableCell,
            End::Delimited(Delimiter::Bold) => Event::EndBold,
            End::Delimited(Delimiter::Italic) => Event::EndItalic,
            End::Delimited(Delimiter::Underline) => Event::EndUnderline,
            End::Delimited(Delimiter::Strikethrough) => Event::EndStrikethrough,
            End::Delimited(Delimiter::Box) => Event::EndBox,
            End::Delimited(Delimiter::Center) => Event::EndCenter,
            End::Delimited(Delimiter::Color) => Event::EndColor,
            End::Script(Script::Super) => Event::EndSuperscript,
            End::Script(Script::Sub) => Event::EndSubscript,
            End::Link => Event::EndLink,
            End::WikiLink => Event::EndWikiLink,
        });
    }

    fn start_paragraph(&mut self, _: Span) {
        self.0.receive(Event::StartParagraph);
    }

    fn start_heading(
        &mut self,
        level: u8,
        fold: Option<Fold>,
        numbering: HeadingNumbering,
        _: Span,
    ) {
        self.0.receive(Event::StartHeading {
            level,
            fold,
            numbering,
        });
    }

    fn start_title_bar(&mut self, _: Span) {
        self.0.receive(Event::StartTitleBar);
    }

    fn start_blockquote(&mut self, params: Params, _: Span) {
        self.0.receive(Event::StartBlockquote { params });
    }

    fn start_container(&mut self, kind: ContainerKind, params: Params, _: Span) {
        self.0.receive(Event::StartContainer { kind, params });
    }

    fn start_list(&mut self, ordered: bool, _: Span) {
        self.0.receive(Event::StartList { ordered });
    }

    fn start_list_item(&mut self, implicit: bool, fold: Option<Fold>, _: Span) {
        self.0.receive(Event::StartListItem { implicit, fold });
    }

    fn start_definition_list(&mut self, _: Span) {
        self.0.receive(Event::StartDefinitionList);
    }

    fn start_definition_item(&mut self, _: Span) {
        self.0.receive(Event::StartDefinitionItem);
    }

    fn start_definition_term(&mut self, _: Span) {
        self.0.receive(Event::StartDefinitionTerm);
    }

    fn start_definition_desc(&mut self, _: Span) {
        self.0.receive(Event::StartDefinitionDesc);
    }

    fn start_table(&mut self, _: Span) {
        self.0.receive(Event::StartTable);
    }

    fn start_table_row(&mut self, delimiter: RowDelimiter, _: Span) {
        self.0.receive(Event::StartTableRow { delimiter });
    }

    fn start_table_cell(&mut self, _: Span) {
        self.0.receive(Event::StartTableCell);
    }

    fn code_block(&mut self, params: Params, content: &'a str, _: Span) {
        let content = Cow::Borrowed(content);
        self.0.receive(Event::CodeBlock { params, content });
    }

    fn preformatted(&mut self, wiki: bool, content: &'a str, _: Span) {
        let content = Cow::Borrowed(content);
        self.0.receive(Event::Preformatted { wiki, content });
    }

    fn horizontal_rule(&mut self, width: usize, _: Span) {
        self.0.receive(Event::HorizontalRule { width });
    }

    fn page_break(&mut self, _: Span) {
        self.0.receive(Event::PageBreak);
    }

    fn start_delimited(&mut self, delimiter: Delimiter, _: Span) {
        self.0.receive(match delimiter {
            Delimiter::Bold => Event::StartBold,
            Delimiter::Italic => Event::StartItalic,
            Delimiter::Underline => Event::StartUnderline,
            Delimiter::Strikethrough => Event::StartStrikethrough,
            Delimiter::Box => Event::StartBox,
            Delimiter::Center => Event::StartCenter,
            Delimiter::Color => return,
        });
    }

    fn start_color(&mut self, foreground: &'a str, background: Option<&'a str>, _: Span) {
        self.0.receive(Event::StartColor {
            foreground: Cow::Borrowed(foreground),
            background: background.map(Cow::Borrowed),
        });
    }

    fn start_script(&mut self, script: Script, _: Span) {
        self.0.receive(match script {
            Script::Super => Event::StartSuperscript,
            Script::Sub => Event::StartSubscript,
        });
    }

    fn start_link(&mut self, url: Cow<'a, str>, relation: Option<Cow<'a, str>>, _: Span) {
        self.0.receive(Event::StartLink { url, relation });
    }

    fn start_wiki_link(
        &mut self,
        page: Cow<'a, str>,
        anchor: Option<Cow<'a, str>>,
        relation: Option<&'a str>,
        _: Span,
    ) {
        self.0.receive(Event::StartWikiLink {
            page,
            anchor,
            relation: relation.map(Cow::Borrowed),
        });
    }

    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        self.0.receive(Event::Text(text));
    }

    fn soft_break(&mut self, _: Span) {
        self.0.receive(Event::SoftBreak);
    }

    fn line_break(&mut self, _: Span) {
        self.0.receive(Event::LineBreak);
    }

    fn inline_code(&mut self, content: Cow<'a, str>, _: Span) {
        self.0.receive(Event::InlineCode(content));
    }

    fn image(&mut self, url: String, alt: String, params: Params, _: Span) {
        self.0.receive(Event::InlineImage { url, alt, params });
    }

    fn nowiki(&mut self, content: &'a str, _: Span) {
        self.0.receive(Event::Nowiki(Cow::Borrowed(content)));
    }

    fn inline_preformatted(&mut self, wiki: bool, content: &'a str, _: Span) {
        let content = Cow::Borrowed(content);
        self.0.receive(Event::InlinePreformatted { wiki, content });
    }

    fn comment(&mut self, html: bool, content: &'a str, _: Span) {
        let content = Cow::Borrowed(content);
        self.0.receive(Event::Comment { html, content });
    }

    fn char_ref(&mut self, source: &'a str, ch: char, _: Span) {
        let source = Cow::Borrowed(source);
        self.0.receive(Event::CharRef { source, ch });
    }

    fn plugin(&mut self, name: &'a str, args: &'a str, body: Option<&'a str>, _: Span) {
        self.0.receive(Event::Plugin {
            name: Cow::Borrowed(name),
            args: Cow::Borrowed(args),
            body: body.map(Cow::Borrowed),
        });
    }
}
