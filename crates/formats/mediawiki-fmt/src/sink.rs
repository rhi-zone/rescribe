//! What the parser reports to.

use std::borrow::Cow;

use crate::ast::{Diagnostic, HtmlTag, LinkKind, Span};

pub(crate) type Str<'a> = Cow<'a, str>;

/// Which container an [`end`](Sink::end) closes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Container {
    Paragraph,
    Heading,
    Preformatted,
    Blockquote,
    HtmlBlock,
    List,
    ListItem,
    DefinitionList,
    DefinitionTerm,
    DefinitionDesc,
    Table,
    TableCaption,
    TableRow,
    TableCell,
    Bold,
    Italic,
    Strikeout,
    Underline,
    Subscript,
    Superscript,
    Code,
    Html,
    Image,
    Footnote,
}

/// Receives the parser's output, one method per construct. The span of a
/// `start_*` method is the opening delimiter and that of an `end` method the
/// closing one, either empty if the source has none; other spans cover the
/// whole construct. Starts and ends are always balanced.
pub(crate) trait Sink<'a> {
    fn start_paragraph(&mut self, span: Span);
    fn start_heading(&mut self, level: u8, span: Span);
    fn start_preformatted(&mut self, span: Span);
    fn start_blockquote(&mut self, attrs: Str<'a>, span: Span);
    fn start_html_block(&mut self, tag: HtmlTag<'a>, span: Span);
    fn start_list(&mut self, ordered: bool, span: Span);
    fn start_list_item(&mut self, span: Span);
    fn start_definition_list(&mut self, span: Span);
    fn start_definition_term(&mut self, span: Span);
    fn start_definition_desc(&mut self, same_line: bool, span: Span);
    fn start_table(&mut self, attrs: Str<'a>, span: Span);
    fn start_table_caption(&mut self, attrs: Str<'a>, span: Span);
    fn start_table_row(&mut self, marker: bool, attrs: Str<'a>, span: Span);
    fn start_table_cell(&mut self, is_header: bool, same_line: bool, attrs: Str<'a>, span: Span);
    fn start_bold(&mut self, tag: Option<HtmlTag<'a>>, span: Span);
    fn start_italic(&mut self, tag: Option<HtmlTag<'a>>, span: Span);
    fn start_strikeout(&mut self, tag: HtmlTag<'a>, span: Span);
    fn start_underline(&mut self, attrs: Str<'a>, span: Span);
    fn start_subscript(&mut self, attrs: Str<'a>, span: Span);
    fn start_superscript(&mut self, attrs: Str<'a>, span: Span);
    fn start_code(&mut self, tag: HtmlTag<'a>, span: Span);
    fn start_html(&mut self, tag: HtmlTag<'a>, span: Span);
    fn start_link(&mut self, kind: LinkKind, target: Str<'a>, span: Span);
    fn start_image(
        &mut self,
        namespace: Str<'a>,
        target: Str<'a>,
        options: Vec<Str<'a>>,
        span: Span,
    );
    fn start_footnote(&mut self, label: Str<'a>, attrs: Str<'a>, span: Span);

    fn end(&mut self, container: Container, span: Span);
    fn end_link(&mut self, trail: Str<'a>, span: Span);

    fn code_block(
        &mut self,
        tag: &'static str,
        language: Option<Str<'a>>,
        attrs: Str<'a>,
        content: Str<'a>,
        span: Span,
    );
    fn pre_block(&mut self, attrs: Str<'a>, content: Str<'a>, span: Span);
    fn block_comment(&mut self, content: Str<'a>, span: Span);
    fn redirect(&mut self, target: Str<'a>, span: Span);
    fn horizontal_rule(&mut self, tag: Option<HtmlTag<'a>>, span: Span);

    fn text(&mut self, text: Str<'a>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, attrs: Str<'a>, span: Span);
    fn footnote_ref(&mut self, label: Str<'a>, attrs: Str<'a>, span: Span);
    fn math_inline(&mut self, attrs: Str<'a>, source: Str<'a>, span: Span);
    fn template(&mut self, content: Str<'a>, span: Span);
    fn nowiki(&mut self, content: Str<'a>, span: Span);
    fn magic_word(&mut self, word: Str<'a>, span: Span);
    fn inline_comment(&mut self, content: Str<'a>, span: Span);
    fn extension(&mut self, tag: HtmlTag<'a>, content: Option<Str<'a>>, span: Span);
    fn raw_inline(&mut self, content: Str<'a>, span: Span);

    fn diagnostic(&mut self, _diagnostic: Diagnostic) {}
}
