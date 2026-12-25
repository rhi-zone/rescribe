//! What the parser tells its three users: one method per construct, called in
//! document order. [`parse`](crate::parse()) builds nodes in them; `events()`
//! and `StreamingParser` build events.

use crate::ast::{
    Alignment, Attribute, BlockForm, CodeFence, Delimiter, Diagnostic, MathFormat, QuizItemKind,
    ReferenceForm, Span, Substitution,
};
use std::borrow::Cow;

/// What a pair of emphasis-like delimiters does.
#[derive(Clone, Copy)]
pub(crate) enum Style {
    Strong(Delimiter),
    Emphasis(Delimiter),
    Underline,
    Strikethrough,
    Subscript,
    Superscript,
}

/// The `start_*` methods of blocks whose end is not known yet get the offset
/// they start at. All other spans cover the whole construct.
pub(crate) trait Sink {
    fn diagnostic(&mut self, _diagnostic: Diagnostic) {}

    fn start_paragraph(&mut self, span: Span);
    fn end_paragraph(&mut self, span: Span);
    fn start_heading(&mut self, level: u8, setext: bool, span: Span);
    fn end_heading(&mut self, span: Span);
    fn start_blockquote(&mut self, form: BlockForm, attributes: Vec<Attribute>, at: usize);
    fn end_blockquote(&mut self, span: Span);
    fn start_special_block(
        &mut self,
        name: &str,
        form: BlockForm,
        attributes: Vec<Attribute>,
        at: usize,
    );
    fn end_special_block(&mut self, span: Span);
    fn start_list(&mut self, ordered: bool, marker: char, at: usize);
    fn end_list(&mut self, span: Span);
    fn start_list_item(&mut self, number: Option<u32>, at: usize);
    fn end_list_item(&mut self, span: Span);
    /// Between two items of a list, or two children of an item.
    fn blank_line(&mut self);
    fn start_definition_list(&mut self, at: usize);
    fn end_definition_list(&mut self, span: Span);
    fn start_definition_term(&mut self, span: Span);
    fn end_definition_term(&mut self, span: Span);
    fn start_definition(&mut self, at: usize);
    fn end_definition(&mut self, span: Span);
    fn start_footnote_definition(&mut self, label: &str, endnote: bool, at: usize);
    fn end_footnote_definition(&mut self, span: Span);
    fn start_table(&mut self, alignments: Vec<Alignment>, at: usize);
    fn end_table(&mut self, span: Span);
    fn start_table_row(&mut self, header: bool, span: Span);
    fn end_table_row(&mut self, span: Span);
    fn start_table_cell(&mut self, span: Span);
    fn end_table_cell(&mut self, span: Span);
    fn start_quiz_item(&mut self, kind: QuizItemKind, span: Span);
    fn end_quiz_item(&mut self, span: Span);
    fn start_quiz_hint(&mut self, at: usize);
    fn end_quiz_hint(&mut self, span: Span);
    fn start_written_answer(&mut self, at: usize);
    fn end_written_answer(&mut self, span: Span);
    fn quiz_answer(&mut self, points: String, content: &str, span: Span);
    fn code_block(
        &mut self,
        language: Option<String>,
        meta: Option<String>,
        fence: CodeFence,
        content: &str,
        span: Span,
    );
    fn html_block(&mut self, content: &str, span: Span);
    fn link_definition(&mut self, label: String, url: String, title: Option<String>, span: Span);
    fn horizontal_rule(&mut self, marker: char, span: Span);
    fn page_break(&mut self, span: Span);
    fn directive(&mut self, keyword: &str, argument: &str, span: Span);
    fn malformed_braces(&mut self, content: &str, span: Span);
    fn block_attributes(&mut self, attributes: Vec<Attribute>, attached: bool, span: Span);
    fn settings(&mut self, content: String, span: Span);

    fn text(&mut self, text: Cow<'_, str>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, backslash: bool, span: Span);
    fn start_style(&mut self, style: Style, span: Span);
    fn end_style(&mut self, style: Style, span: Span);
    fn start_span(&mut self, span: Span);
    fn end_span(&mut self, span: Span);
    fn start_link(&mut self, url: String, title: Option<String>, span: Span);
    fn end_link(&mut self, span: Span);
    fn start_image(&mut self, url: String, title: Option<String>, span: Span);
    fn end_image(&mut self, span: Span);
    fn start_reference(&mut self, label: String, form: ReferenceForm, image: bool, span: Span);
    fn end_reference(&mut self, span: Span);
    fn code(&mut self, content: String, span: Span);
    fn math(&mut self, content: String, format: MathFormat, span: Span);
    fn autolink(&mut self, url: String, email: bool, span: Span);
    fn footnote_ref(&mut self, label: String, endnote: bool, span: Span);
    fn inline_attributes(&mut self, attributes: Vec<Attribute>, span: Span);
    fn emoji(&mut self, name: String, span: Span);
    fn blank(&mut self, length: usize, span: Span);
    fn substitution(&mut self, substitution: Substitution, span: Span);
    fn html(&mut self, content: String, span: Span);
}
