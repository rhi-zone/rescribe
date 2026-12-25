//! What the parser reports to. The tree builder and the event readers each implement [`Sink`].

use std::borrow::Cow;

use crate::ast::{
    CellKind, CodeDelimiter, ColumnAlign, CommentStyle, PlaceholderKind, QuoteStyle, Span,
};
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
use crate::events::Event;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Style {
    Bold,
    Italic,
    Strikethrough,
    Superscript,
    Subscript,
}

/// A construct with content, as named in [`Sink::end`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Construct {
    Paragraph,
    Heading,
    Blockquote,
    List,
    ListItem,
    CodeBlock,
    MathBlock,
    Table,
    TableRow,
    TableCell,
    DefinitionList,
    DefinitionTerm,
    DefinitionDesc,
    Comment,
    Style(Style),
    Link,
}

/// Receives the document as the parser recognizes it. For `start_*` the span covers the opening
/// delimiter, for `end` the closing one; for everything else, the whole construct.
pub(crate) trait Sink<'a> {
    fn start_paragraph(&mut self, span: Span);
    fn start_heading(&mut self, level: usize, centered: bool, span: Span);
    fn start_blockquote(&mut self, style: QuoteStyle, span: Span);
    fn start_list(&mut self, ordered: bool, indent: usize, span: Span);
    fn start_list_item(&mut self, marker: Cow<'a, str>, checkbox: Option<char>, span: Span);
    fn start_code_block(&mut self, attributes: Option<Cow<'a, str>>, span: Span);
    fn code_line(&mut self, line: Cow<'a, str>, span: Span);
    fn start_math_block(&mut self, environment: Option<Cow<'a, str>>, span: Span);
    fn math_line(&mut self, line: Cow<'a, str>, span: Span);
    fn horizontal_rule(&mut self, span: Span);
    fn start_table(&mut self, centered: bool, span: Span);
    fn table_separator(&mut self, columns: Vec<ColumnAlign>, span: Span);
    fn start_table_row(&mut self, span: Span);
    fn start_table_cell(&mut self, kind: CellKind, span: Span);
    fn start_definition_list(&mut self, span: Span);
    fn start_definition_term(&mut self, span: Span);
    fn start_definition_desc(&mut self, on_term_line: bool, span: Span);
    fn placeholder(&mut self, kind: PlaceholderKind, value: Option<Cow<'a, str>>, span: Span);
    fn plain_html(&mut self, html: Cow<'a, str>, span: Span);
    fn start_comment(&mut self, style: CommentStyle, span: Span);
    fn comment_line(&mut self, line: Cow<'a, str>, span: Span);

    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn start_style(&mut self, style: Style, span: Span);
    fn code(&mut self, code: Cow<'a, str>, delimiter: CodeDelimiter, span: Span);
    fn math(&mut self, math: Cow<'a, str>, span: Span);
    fn start_link(&mut self, url: Cow<'a, str>, described: bool, span: Span);
    fn image(
        &mut self,
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        style: Option<Cow<'a, str>>,
        span: Span,
    );
    fn url(&mut self, url: Cow<'a, str>, span: Span);
    /// Tag names separated by `:`, without the outer colons.
    fn tags(&mut self, tags: Cow<'a, str>, span: Span);
    fn html(&mut self, tag: Cow<'a, str>, span: Span);
    fn keyword(&mut self, word: Cow<'a, str>, span: Span);

    fn end(&mut self, construct: Construct, span: Span);
}

/// Hands every construct to a function as an [`Event`].
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
pub(crate) struct EventSink<F>(pub(crate) F);

#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
impl<'a, F: FnMut(Event<'a>, Span)> Sink<'a> for EventSink<F> {
    fn start_paragraph(&mut self, span: Span) {
        (self.0)(Event::StartParagraph, span);
    }

    fn start_heading(&mut self, level: usize, centered: bool, span: Span) {
        (self.0)(Event::StartHeading { level, centered }, span);
    }

    fn start_blockquote(&mut self, style: QuoteStyle, span: Span) {
        (self.0)(Event::StartBlockquote { style }, span);
    }

    fn start_list(&mut self, ordered: bool, indent: usize, span: Span) {
        (self.0)(Event::StartList { ordered, indent }, span);
    }

    fn start_list_item(&mut self, marker: Cow<'a, str>, checkbox: Option<char>, span: Span) {
        (self.0)(Event::StartListItem { marker, checkbox }, span);
    }

    fn start_code_block(&mut self, attributes: Option<Cow<'a, str>>, span: Span) {
        (self.0)(Event::StartCodeBlock { attributes }, span);
    }

    fn code_line(&mut self, line: Cow<'a, str>, span: Span) {
        (self.0)(Event::CodeLine(line), span);
    }

    fn start_math_block(&mut self, environment: Option<Cow<'a, str>>, span: Span) {
        (self.0)(Event::StartMathBlock { environment }, span);
    }

    fn math_line(&mut self, line: Cow<'a, str>, span: Span) {
        (self.0)(Event::MathLine(line), span);
    }

    fn horizontal_rule(&mut self, span: Span) {
        (self.0)(Event::HorizontalRule, span);
    }

    fn start_table(&mut self, centered: bool, span: Span) {
        (self.0)(Event::StartTable { centered }, span);
    }

    fn table_separator(&mut self, columns: Vec<ColumnAlign>, span: Span) {
        (self.0)(Event::TableSeparator(columns), span);
    }

    fn start_table_row(&mut self, span: Span) {
        (self.0)(Event::StartTableRow, span);
    }

    fn start_table_cell(&mut self, kind: CellKind, span: Span) {
        (self.0)(Event::StartTableCell { kind }, span);
    }

    fn start_definition_list(&mut self, span: Span) {
        (self.0)(Event::StartDefinitionList, span);
    }

    fn start_definition_term(&mut self, span: Span) {
        (self.0)(Event::StartDefinitionTerm, span);
    }

    fn start_definition_desc(&mut self, on_term_line: bool, span: Span) {
        (self.0)(Event::StartDefinitionDesc { on_term_line }, span);
    }

    fn placeholder(&mut self, kind: PlaceholderKind, value: Option<Cow<'a, str>>, span: Span) {
        (self.0)(Event::Placeholder { kind, value }, span);
    }

    fn plain_html(&mut self, html: Cow<'a, str>, span: Span) {
        (self.0)(Event::PlainHtml(html), span);
    }

    fn start_comment(&mut self, style: CommentStyle, span: Span) {
        (self.0)(Event::StartComment { style }, span);
    }

    fn comment_line(&mut self, line: Cow<'a, str>, span: Span) {
        (self.0)(Event::CommentLine(line), span);
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        (self.0)(Event::Text(text), span);
    }

    fn soft_break(&mut self, span: Span) {
        (self.0)(Event::SoftBreak, span);
    }

    fn start_style(&mut self, style: Style, span: Span) {
        let event = match style {
            Style::Bold => Event::StartBold,
            Style::Italic => Event::StartItalic,
            Style::Strikethrough => Event::StartStrikethrough,
            Style::Superscript => Event::StartSuperscript,
            Style::Subscript => Event::StartSubscript,
        };
        (self.0)(event, span);
    }

    fn code(&mut self, code: Cow<'a, str>, delimiter: CodeDelimiter, span: Span) {
        (self.0)(Event::InlineCode { code, delimiter }, span);
    }

    fn math(&mut self, math: Cow<'a, str>, span: Span) {
        (self.0)(Event::InlineMath(math), span);
    }

    fn start_link(&mut self, url: Cow<'a, str>, described: bool, span: Span) {
        (self.0)(Event::StartLink { url, described }, span);
    }

    fn image(
        &mut self,
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        style: Option<Cow<'a, str>>,
        span: Span,
    ) {
        (self.0)(Event::InlineImage { url, alt, style }, span);
    }

    fn url(&mut self, url: Cow<'a, str>, span: Span) {
        (self.0)(Event::Url(url), span);
    }

    fn tags(&mut self, tags: Cow<'a, str>, span: Span) {
        (self.0)(Event::Tags(tags), span);
    }

    fn html(&mut self, tag: Cow<'a, str>, span: Span) {
        (self.0)(Event::InlineHtml(tag), span);
    }

    fn keyword(&mut self, word: Cow<'a, str>, span: Span) {
        (self.0)(Event::Keyword(word), span);
    }

    fn end(&mut self, construct: Construct, span: Span) {
        let event = match construct {
            Construct::Paragraph => Event::EndParagraph,
            Construct::Heading => Event::EndHeading,
            Construct::Blockquote => Event::EndBlockquote,
            Construct::List => Event::EndList,
            Construct::ListItem => Event::EndListItem,
            Construct::CodeBlock => Event::EndCodeBlock,
            Construct::MathBlock => Event::EndMathBlock,
            Construct::Table => Event::EndTable,
            Construct::TableRow => Event::EndTableRow,
            Construct::TableCell => Event::EndTableCell,
            Construct::DefinitionList => Event::EndDefinitionList,
            Construct::DefinitionTerm => Event::EndDefinitionTerm,
            Construct::DefinitionDesc => Event::EndDefinitionDesc,
            Construct::Comment => Event::EndComment,
            Construct::Style(Style::Bold) => Event::EndBold,
            Construct::Style(Style::Italic) => Event::EndItalic,
            Construct::Style(Style::Strikethrough) => Event::EndStrikethrough,
            Construct::Style(Style::Superscript) => Event::EndSuperscript,
            Construct::Style(Style::Subscript) => Event::EndSubscript,
            Construct::Link => Event::EndLink,
        };
        (self.0)(event, span);
    }
}
