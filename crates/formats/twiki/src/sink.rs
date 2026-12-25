//! What the parsing functions read from and report to. Each reader API supplies its own
//! [`Sink`]; the calls are statically dispatched.

use std::borrow::Cow;

use crate::ast::{CellAlign, CodeTag, Diagnostic, ListStyle, Span};

/// Inline markup that takes no parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpanKind {
    Bold,
    Italic,
    BoldItalic,
    Strikethrough,
    Superscript,
    Subscript,
    Underline,
}

#[derive(Clone, Copy)]
pub(crate) struct HeadingFormat {
    pub level: u8,
    pub no_toc: bool,
    pub html: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct CellFormat {
    pub is_header: bool,
    pub align: CellAlign,
    pub colspan: u32,
    pub continues_above: bool,
}

/// One method per construct. `end_*` methods get the span of the whole construct, and again
/// the parameters its `start_*` method got where the parser still has them.
pub(crate) trait Sink<'a> {
    fn start_paragraph(&mut self);
    fn end_paragraph(&mut self, span: Span);
    fn start_heading(&mut self, format: HeadingFormat);
    fn end_heading(&mut self, format: HeadingFormat, span: Span);
    fn start_list(&mut self, style: ListStyle);
    fn end_list(&mut self, style: ListStyle, span: Span);
    fn start_list_item(&mut self, number: Option<u32>, icon: Option<Cow<'a, str>>);
    fn end_list_item(&mut self, span: Span);
    fn start_definition_list(&mut self);
    fn end_definition_list(&mut self, span: Span);
    fn start_definition_item(&mut self, legacy: bool);
    fn end_definition_item(&mut self, span: Span);
    fn start_term(&mut self);
    fn end_term(&mut self);
    fn start_description(&mut self);
    fn end_description(&mut self);
    fn start_table(&mut self);
    fn end_table(&mut self, span: Span);
    fn start_row(&mut self);
    fn end_row(&mut self, span: Span);
    fn start_cell(&mut self, format: CellFormat);
    fn end_cell(&mut self, format: CellFormat, span: Span);
    fn start_quote(&mut self, attrs: Cow<'a, str>);
    fn end_quote(&mut self, span: Span);
    fn code_block(&mut self, content: Cow<'a, str>, tag: CodeTag, attrs: Cow<'a, str>, span: Span);
    fn literal(&mut self, content: Cow<'a, str>, attrs: Cow<'a, str>, span: Span);
    fn comment(&mut self, content: Cow<'a, str>, span: Span);
    fn rule(&mut self, html: bool, span: Span);
    fn raw_block(&mut self, content: Cow<'a, str>, span: Span);

    fn start_span(&mut self, kind: SpanKind);
    fn end_span(&mut self, kind: SpanKind, span: Span);
    fn start_element(&mut self, tag: Cow<'a, str>, attrs: Cow<'a, str>);
    fn end_element(&mut self, tag: Cow<'a, str>, attrs: Cow<'a, str>, span: Span);
    fn start_link(&mut self, url: Cow<'a, str>);
    fn end_link(&mut self, url: Cow<'a, str>, span: Span);
    fn text(&mut self, text: Cow<'a, str>, span: Span);
    fn escape(&mut self, source: Cow<'a, str>, text: Cow<'a, str>, span: Span);
    fn soft_break(&mut self, span: Span);
    fn line_break(&mut self, html: bool, span: Span);
    fn code(&mut self, source: Cow<'a, str>, span: Span);
    fn bold_code(&mut self, source: Cow<'a, str>, span: Span);
    fn verbatim(&mut self, content: Cow<'a, str>, tag: CodeTag, attrs: Cow<'a, str>, span: Span);
    fn autolink(&mut self, url: Cow<'a, str>, email: bool, span: Span);
    fn image(&mut self, url: String, alt: String, attrs: Vec<(String, String)>, span: Span);
    fn raw_inline(&mut self, content: Cow<'a, str>, span: Span);
    fn html(&mut self, content: Cow<'a, str>, span: Span);
    fn wiki_word(&mut self, word: Cow<'a, str>, span: Span);
    fn anchor(&mut self, name: Cow<'a, str>, span: Span);

    fn diagnostic(&mut self, diagnostic: Diagnostic);
}

/// A window onto the input. All positions in the parser are offsets into the whole input;
/// `base` is the offset of `buf[0]`.
#[derive(Clone, Copy)]
pub(crate) struct Src<'a> {
    pub buf: &'a [u8],
    pub base: usize,
}

impl<'a> Src<'a> {
    pub fn end(self) -> usize {
        self.base + self.buf.len()
    }
    pub fn slice(self, start: usize, end: usize) -> &'a [u8] {
        &self.buf[start - self.base..end - self.base]
    }
}

/// Decode source bytes: invalid UTF-8 becomes U+FFFD, CRLF becomes LF.
///
/// Decoding slices instead of the whole input keeps spans exact when the input isn't UTF-8.
pub(crate) fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let text = String::from_utf8_lossy(bytes);
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        text
    }
}

pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

pub(crate) fn is_blank(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| is_space(b))
}

/// Shrink `[start, end)`, offsets into `bytes`, past surrounding whitespace.
pub(crate) fn trim(bytes: &[u8], mut start: usize, mut end: usize) -> (usize, usize) {
    while start < end && is_space(bytes[start]) {
        start += 1;
    }
    while end > start && is_space(bytes[end - 1]) {
        end -= 1;
    }
    (start, end)
}

/// Like [`trim`], and drop escaped line ends that no text follows.
pub(crate) fn trim_text(bytes: &[u8], start: usize, end: usize) -> (usize, usize) {
    let (start, mut end) = trim(bytes, start, end);
    while end > start
        && bytes[end - 1] == b'\\'
        && matches!(bytes[end..], [b'\n', ..] | [b'\r', b'\n', ..])
    {
        end = trim(bytes, start, end - 1).1;
    }
    (start, end)
}

/// Whether the newline at `i` is escaped by a backslash.
pub(crate) fn is_continued(bytes: &[u8], i: usize) -> bool {
    matches!(bytes[..i], [.., b'\\', b'\r'] | [.., b'\\'])
}
