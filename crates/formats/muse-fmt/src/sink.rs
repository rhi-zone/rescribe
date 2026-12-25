//! What the parser reports to: a method per construct, so that `parse()` can
//! build nodes directly and the event APIs can build events.

use std::borrow::Cow;

use crate::ast::*;

type Str<'a> = Cow<'a, str>;

/// Receives what the parser finds. End methods repeat what the start method
/// got, and have the span of the whole construct.
pub(crate) trait Sink<'a> {
    fn diagnostic(&mut self, diagnostic: Diagnostic);

    fn start_document(&mut self);
    fn end_document(&mut self, span: Span);
    fn directive(&mut self, name: Str<'a>, value: Str<'a>, span: Span);

    fn start_paragraph(&mut self);
    fn end_paragraph(&mut self, span: Span);
    fn start_heading(&mut self, level: u8, anchor: Option<&HeadingAnchor>);
    fn end_heading(&mut self, level: u8, anchor: Option<HeadingAnchor>, span: Span);
    fn start_quote(&mut self, syntax: BlockSyntax);
    fn end_quote(&mut self, syntax: BlockSyntax, span: Span);
    fn start_center(&mut self, syntax: BlockSyntax);
    fn end_center(&mut self, syntax: BlockSyntax, span: Span);
    fn start_right(&mut self, syntax: BlockSyntax);
    fn end_right(&mut self, syntax: BlockSyntax, span: Span);
    fn start_region(&mut self, kind: &RegionKind);
    fn end_region(&mut self, kind: RegionKind, span: Span);
    fn start_verse(&mut self, syntax: VerseSyntax);
    fn end_verse(&mut self, syntax: VerseSyntax, span: Span);
    fn start_verse_line(&mut self, indent: usize);
    fn end_verse_line(&mut self, indent: usize, span: Span);
    fn start_note(&mut self, label: &Str<'a>, secondary: bool);
    fn end_note(&mut self, label: String, secondary: bool, span: Span);

    fn start_list(&mut self, kind: ListKind, indent: usize);
    fn end_list(&mut self, kind: ListKind, indent: usize, span: Span);
    fn start_item(&mut self);
    fn end_item(&mut self, span: Span);
    fn start_definitions(&mut self, indent: usize);
    fn end_definitions(&mut self, indent: usize, span: Span);
    fn start_term(&mut self);
    fn end_term(&mut self, span: Span);
    fn start_description(&mut self);
    fn end_description(&mut self, span: Span);

    fn start_table(&mut self);
    fn end_table(&mut self, span: Span);
    fn start_row(&mut self, kind: &RowKind);
    fn end_row(&mut self, kind: RowKind, span: Span);
    fn start_cell(&mut self);
    fn end_cell(&mut self, span: Span);

    fn code_block(&mut self, content: Str<'a>, syntax: CodeBlockSyntax, span: Span);
    fn src_block(&mut self, lang: Option<String>, content: Str<'a>, span: Span);
    fn literal_block(&mut self, style: Option<String>, exact: bool, content: Str<'a>, span: Span);
    fn comment(&mut self, content: Str<'a>, syntax: CommentSyntax, span: Span);
    fn grid_table(&mut self, content: Str<'a>, span: Span);
    fn evaluated_block(&mut self, source: Str<'a>, span: Span);
    fn horizontal_rule(&mut self, span: Span);
    fn page_break(&mut self, span: Span);

    fn text(&mut self, text: Str<'a>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, span: Span);
    fn no_break_space(&mut self, span: Span);
    fn start_bold(&mut self, syntax: MarkupSyntax);
    fn end_bold(&mut self, syntax: MarkupSyntax, span: Span);
    fn start_italic(&mut self, syntax: MarkupSyntax);
    fn end_italic(&mut self, syntax: MarkupSyntax, span: Span);
    fn start_underline(&mut self);
    fn end_underline(&mut self, span: Span);
    fn start_strikethrough(&mut self);
    fn end_strikethrough(&mut self, span: Span);
    fn start_superscript(&mut self);
    fn end_superscript(&mut self, span: Span);
    fn start_subscript(&mut self);
    fn end_subscript(&mut self, span: Span);
    fn start_span(&mut self, kind: &SpanKind);
    fn end_span(&mut self, kind: SpanKind, span: Span);
    fn start_link(&mut self, url: &Str<'a>);
    fn end_link(&mut self, url: Str<'a>, span: Span);
    fn start_image(&mut self, src: &Str<'a>, options: Option<&Str<'a>>);
    fn end_image(&mut self, src: Str<'a>, options: Option<Str<'a>>, span: Span);
    fn code(&mut self, content: Str<'a>, syntax: MarkupSyntax, span: Span);
    fn footnote_ref(&mut self, label: Str<'a>, secondary: bool, span: Span);
    fn anchor(&mut self, name: Str<'a>, span: Span);
    fn ruby(&mut self, base: Str<'a>, text: Str<'a>, span: Span);
    fn math(&mut self, content: Str<'a>, span: Span);
    fn literal(&mut self, style: Option<String>, exact: bool, content: Str<'a>, span: Span);
    fn cite(&mut self, kind: Option<String>, content: Str<'a>, span: Span);
    fn evaluated(&mut self, source: Str<'a>, span: Span);
}
