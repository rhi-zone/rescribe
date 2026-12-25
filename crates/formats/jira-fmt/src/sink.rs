//! What the parser reports, one method per construct, so that each API builds its own result
//! directly: a tree ([`crate::parse`]) or events ([`crate::events`]).

use std::borrow::Cow;

use crate::ast::{Diagnostic, LinkForm, ListMarker, Param, Span};
use crate::inline::Phrase;

/// A construct that contains others.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Construct {
    Paragraph,
    Heading,
    QuoteLine,
    Quote,
    Panel,
    List,
    Item,
    Table,
    Row,
    Cell,
    Phrase(Phrase),
    Link,
    Color,
}

/// Receives the constructs of a document in order. Starts give the position where the construct
/// starts; `end` gives the span of the whole construct. They nest properly.
pub(crate) trait Sink<'s> {
    fn start_paragraph(&mut self, at: usize);
    fn start_heading(&mut self, level: u8, at: usize);
    fn start_quote_line(&mut self, at: usize);
    fn start_quote(&mut self, params: Vec<Param>, at: usize);
    fn start_panel(&mut self, title: Option<String>, params: Vec<Param>, at: usize);
    fn start_list(&mut self, marker: ListMarker, at: usize);
    fn start_item(&mut self, at: usize);
    fn start_table(&mut self, at: usize);
    fn start_row(&mut self, at: usize);
    fn start_cell(&mut self, is_header: bool, at: usize);
    fn start_phrase(&mut self, phrase: Phrase, at: usize);
    fn start_link(
        &mut self,
        url: Cow<'s, str>,
        title: Option<Cow<'s, str>>,
        form: LinkForm,
        at: usize,
    );
    fn start_color(&mut self, color: Cow<'s, str>, at: usize);
    fn end(&mut self, construct: Construct, span: Span);

    fn code_block(
        &mut self,
        language: Option<String>,
        params: Vec<Param>,
        content: &'s str,
        span: Span,
    );
    fn noformat(&mut self, params: Vec<Param>, content: &'s str, span: Span);
    fn rule(&mut self, span: Span);

    fn text(&mut self, text: Cow<'s, str>, span: Span);
    fn code(&mut self, content: Cow<'s, str>, span: Span);
    fn image(&mut self, url: Cow<'s, str>, attributes: Vec<Param>, span: Span);
    fn mention(&mut self, name: Cow<'s, str>, span: Span);
    fn anchor(&mut self, name: Cow<'s, str>, span: Span);
    fn line_break(&mut self, span: Span);
    fn newline(&mut self, span: Span);
    fn en_dash(&mut self, span: Span);
    fn em_dash(&mut self, span: Span);
    fn emoticon(&mut self, source: &'s str, span: Span);
    fn entity(&mut self, source: &'s str, span: Span);
    fn raw_macro(&mut self, source: &'s str, span: Span);

    fn diagnostic(&mut self, diagnostic: Diagnostic);
}
