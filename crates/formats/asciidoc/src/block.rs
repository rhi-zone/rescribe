//! Block parser: a state machine fed one line at a time.
//!
//! [`Machine`] keeps the open containers (delimited blocks, lists, list items)
//! and at most one unfinished leaf (paragraph, verbatim block or table), as
//! positions into the source. It reports what it finds to a [`Sink`], so
//! `parse`, `events` and `StreamingParser` differ only in who feeds the lines
//! and what the sink makes of them.
//!
//! The list rules follow `Parser.read_lines_for_list_item` in Asciidoctor.

use crate::ast::*;
use crate::inline::{
    Context, DocAttrs, Newlines, Notes, attribute, comment_line, scan, unescape_brackets,
};
use crate::sink::{Rebased, Sink};
use crate::source::{SpanMap, normalize_newlines};
use crate::table::Table;
use std::borrow::Cow;
use std::ops::Range;

/// Deepest nesting of containers. Consumers walk the tree recursively; markup
/// for deeper levels is kept as text, with a diagnostic.
pub(crate) const MAX_DEPTH: usize = 100;

/// Depth that content parsed on its own counts for, which bounds how often
/// nested content is copied.
const NESTED_DEPTH: usize = 3;

/// The available part of the source, which starts at position `base`.
#[derive(Clone, Copy)]
pub(crate) struct Src<'s> {
    pub text: &'s str,
    pub base: usize,
}

impl<'s> Src<'s> {
    pub(crate) fn get(&self, range: Range<usize>) -> &'s str {
        &self.text[range.start - self.base..range.end - self.base]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Line<'s> {
    /// Without trailing whitespace.
    pub text: &'s str,
    pub start: usize,
    /// End of `text`.
    pub end: usize,
    /// End of the line including trailing whitespace, without the newline.
    pub full_end: usize,
}

enum Container {
    Delimited {
        delimiter: String,
        start: usize,
    },
    List {
        kind: ListKind,
        start: usize,
    },
    Item {
        start: usize,
    },
    DefinitionList {
        marker: String,
        start: usize,
    },
    /// From the end of a term on; the description opens with its first block.
    Description {
        start: Option<usize>,
    },
}

enum Leaf {
    None,
    Paragraph(Paragraph),
    Verbatim(Verbatim),
    Table(Box<Table>),
}

struct Paragraph {
    /// Including metadata lines and a list marker's checkbox.
    block_start: usize,
    text: Range<usize>,
    lines: usize,
    style: Style,
    form: BlockForm,
    attrs: Attrs,
    /// Whether it is the text of a list item or description, which can't be a
    /// quoted paragraph.
    is_item_text: bool,
}

struct Verbatim {
    block_start: usize,
    delimiter: String,
    content_start: usize,
    /// End of the last content line, if there is one.
    content_end: Option<usize>,
    style: Style,
    attrs: Attrs,
}

/// What a paragraph or delimited block is, from its delimiter and style.
#[derive(Clone)]
enum Style {
    Paragraph,
    Code {
        literal: bool,
        language: Option<String>,
    },
    Quote {
        verse: bool,
        attribution: Option<String>,
        citation: Option<String>,
    },
    MarkdownQuote,
    Div(DivKind),
    Raw,
    Math(String),
    Comment,
}

#[derive(Default)]
struct Metadata {
    attrs: BlockAttrs,
    start: Option<usize>,
    lines: Vec<Range<usize>>,
}

/// An attribute entry whose value continues on the next line.
struct Entry {
    name: String,
    value: String,
    start: usize,
}

/// Which line of the document header can come next.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Header {
    None,
    ExpectAuthor,
    ExpectRevision,
}

pub(crate) struct Machine {
    containers: Vec<Container>,
    leaf: Leaf,
    metadata: Metadata,
    entry: Option<Entry>,
    /// Blank lines since the last other line.
    blank_lines: usize,
    /// Whether a `+` line attaches the next block to the current list item.
    continuation: bool,
    header: Header,
    /// Whether a block other than comments and attribute entries has started.
    started: bool,
    /// Whether the last paragraph is the first such block.
    leading: bool,
    /// Position after the last line that isn't blank.
    pub(crate) last_end: usize,
    /// Nesting depth outside this machine, if it parses a table cell.
    outer_depth: usize,
    pub(crate) attrs: DocAttrs,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Machine {
    pub(crate) fn new() -> Self {
        Machine {
            containers: Vec::new(),
            leaf: Leaf::None,
            metadata: Metadata::default(),
            entry: None,
            blank_lines: 0,
            continuation: false,
            header: Header::None,
            started: false,
            leading: false,
            last_end: 0,
            outer_depth: 0,
            attrs: DocAttrs::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Start of the source that later calls may still need, if they need any
    /// that was already fed.
    pub(crate) fn needed_from(&self) -> Option<usize> {
        let leaf = match &self.leaf {
            Leaf::None => None,
            Leaf::Paragraph(paragraph) => Some(paragraph.text.start),
            Leaf::Verbatim(verbatim) => Some(verbatim.content_start),
            Leaf::Table(table) => table.needed_from(),
        };
        let metadata = self.metadata.lines.first().map(|line| line.start);
        match (leaf, metadata) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(crate) fn warn(&mut self, span: Range<usize>, code: &'static str, message: &str) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(Span::new(span.start, span.end))
                .with_code(code),
        );
    }

    /// Process the line at `start..end`, without its newline.
    pub(crate) fn line<'s>(
        &mut self,
        src: Src<'s>,
        start: usize,
        end: usize,
        out: &mut dyn Sink<'s>,
    ) {
        let mut start = start;
        if start == 0 && self.outer_depth == 0 && src.get(start..end).starts_with('\u{feff}') {
            start += '\u{feff}'.len_utf8();
        }
        let text = src
            .get(start..end)
            .trim_end_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
        let line = Line {
            text,
            start,
            end: start + text.len(),
            full_end: end,
        };
        if let Some(entry) = self.entry.take() {
            self.continue_entry(entry, line, out);
            return;
        }
        if !text.is_empty() && self.close_delimited(src, line, out) {
            return;
        }
        match &mut self.leaf {
            Leaf::Verbatim(verbatim) => {
                verbatim.content_end = Some(line.full_end);
                if !text.is_empty() {
                    self.last_end = line.end;
                }
                return;
            }
            Leaf::Table(_) => {
                self.table_line(src, line, out);
                if !text.is_empty() {
                    self.last_end = line.end;
                }
                return;
            }
            Leaf::Paragraph(_) => {
                if self.continue_paragraph(src, line, out) {
                    return;
                }
            }
            Leaf::None => {}
        }
        self.start_block(src, line, out);
    }

    /// Close everything at the end of the input.
    pub(crate) fn finish<'s>(&mut self, src: Src<'s>, out: &mut dyn Sink<'s>) {
        if let Some(entry) = self.entry.take() {
            self.end_entry(entry, out);
        }
        self.finish_leaf(src, out);
        self.flush_metadata(src, out);
        self.close_to(src, 0, out);
    }

    // ── Containers ────────────────────────────────────────────────────────────

    fn depth(&self) -> usize {
        self.outer_depth + self.containers.len()
    }

    /// Whether the innermost container, not counting list structure around it,
    /// is a list item or description.
    fn in_item(&self) -> bool {
        matches!(
            self.containers.last(),
            Some(Container::Item { .. } | Container::Description { .. })
        )
    }

    fn description_is_empty(&self) -> bool {
        matches!(
            self.containers.last(),
            Some(Container::Description { start: None })
        )
    }

    /// Number of containers up to and including the innermost delimited block.
    fn list_base(&self) -> usize {
        self.containers
            .iter()
            .rposition(|c| matches!(c, Container::Delimited { .. }))
            .map_or(0, |index| index + 1)
    }

    /// Open the description that the block at `start` is the first of.
    fn begin(&mut self, start: usize, out: &mut dyn Sink<'_>) {
        if let Some(Container::Description { start: desc @ None }) = self.containers.last_mut() {
            *desc = Some(start);
            out.open_desc(at(start));
        }
    }

    fn open(&mut self, block: Block, out: &mut dyn Sink<'_>) {
        self.begin(block.span().start, out);
        out.open_block(block);
    }

    /// Send a block without content.
    fn single(&mut self, block: Block, out: &mut dyn Sink<'_>) {
        let span = block.span();
        self.begin(span.start, out);
        out.block(block);
        self.last_end = self.last_end.max(span.end);
    }

    fn pop(&mut self, out: &mut dyn Sink<'_>) {
        let start = match self.containers.pop() {
            Some(
                Container::Delimited { start, .. }
                | Container::List { start, .. }
                | Container::Item { start }
                | Container::DefinitionList { start, .. }
                | Container::Description { start: Some(start) },
            ) => start,
            Some(Container::Description { start: None }) | None => return,
        };
        out.close(Span::new(start, self.last_end.max(start)));
    }

    /// Close containers until `len` are left.
    fn close_to<'s>(&mut self, src: Src<'s>, len: usize, out: &mut dyn Sink<'s>) {
        if self.containers.len() > len {
            self.flush_metadata(src, out);
        }
        while self.containers.len() > len {
            if let Some(Container::Delimited { start, .. }) = self.containers.last() {
                let range = *start..self.last_end;
                self.warn(
                    range,
                    "asciidoc::unclosed-block",
                    "delimited block is not closed",
                );
            }
            self.pop(out);
        }
    }

    /// If `line` is the closing delimiter of the open leaf or of a container,
    /// close it and everything inside.
    fn close_delimited<'s>(
        &mut self,
        src: Src<'s>,
        line: Line<'s>,
        out: &mut dyn Sink<'s>,
    ) -> bool {
        let leaf_closes = match &self.leaf {
            Leaf::Verbatim(verbatim) => verbatim.delimiter == line.text,
            Leaf::Table(table) => table.delimiter == line.text,
            _ => false,
        };
        if leaf_closes {
            self.last_end = line.end;
            self.end_leaf(src, true, out);
        } else {
            let index = self.containers.iter().rposition(
                |c| matches!(c, Container::Delimited { delimiter, .. } if delimiter == line.text),
            );
            let Some(index) = index else {
                return false;
            };
            self.finish_leaf(src, out);
            self.flush_metadata(src, out);
            self.close_to(src, index + 1, out);
            self.last_end = line.end;
            self.pop(out);
        }
        self.blank_lines = 0;
        self.continuation = false;
        true
    }

    // ── Paragraphs and verbatim blocks ────────────────────────────────────────

    /// Add `line` to the open paragraph; `false` if it ends the paragraph
    /// instead, which is then finished.
    fn continue_paragraph<'s>(
        &mut self,
        src: Src<'s>,
        line: Line<'s>,
        out: &mut dyn Sink<'s>,
    ) -> bool {
        let text = line.text;
        if self.underlined_heading(src, line, out) {
            return true;
        }
        let interrupts = text.is_empty()
            || (self.in_item()
                && (text == "+"
                    || list_line(text).is_some_and(|item| self.continues_lists(&item))))
            || is_attribute_line(text)
            || delimiter(text).is_some_and(|d| self.fits(d));
        if interrupts {
            self.finish_leaf(src, out);
            return false;
        }
        self.warn_too_deep(line);
        if let Leaf::Paragraph(paragraph) = &mut self.leaf {
            if let BlockForm::Indented(indent) = &mut paragraph.form {
                let shared = indent
                    .bytes()
                    .zip(text.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                indent.truncate(shared);
            }
            paragraph.text.end = line.end;
            paragraph.lines += 1;
        }
        self.last_end = line.end;
        true
    }

    /// Turn a one-line paragraph into a heading if `line` underlines it.
    fn underlined_heading<'s>(
        &mut self,
        src: Src<'s>,
        line: Line<'s>,
        out: &mut dyn Sink<'s>,
    ) -> bool {
        let depth = self.depth();
        let Leaf::Paragraph(paragraph) = &mut self.leaf else {
            return false;
        };
        if paragraph.lines != 1 || depth > 0 || !matches!(paragraph.style, Style::Paragraph) {
            return false;
        }
        let title = paragraph.text.clone();
        let Some(level) = underline_level(src.get(title.clone()), line.text) else {
            return false;
        };
        let attrs = paragraph.attrs.take();
        let block_start = paragraph.block_start;
        self.leaf = Leaf::None;
        self.last_end = line.end;
        // An underlined title can be the document title.
        self.started = !self.leading;
        self.heading(
            src,
            level,
            HeadingMarker::Underline,
            attrs,
            block_start,
            title,
            out,
        );
        true
    }

    fn finish_leaf<'s>(&mut self, src: Src<'s>, out: &mut dyn Sink<'s>) {
        self.end_leaf(src, false, out);
    }

    fn end_leaf<'s>(&mut self, src: Src<'s>, closed: bool, out: &mut dyn Sink<'s>) {
        match std::mem::replace(&mut self.leaf, Leaf::None) {
            Leaf::None => {}
            Leaf::Paragraph(paragraph) => self.end_paragraph(src, paragraph, out),
            Leaf::Verbatim(verbatim) => self.end_verbatim(src, verbatim, closed, out),
            Leaf::Table(table) => {
                if !closed {
                    let range = table.block_start..self.last_end;
                    self.warn(range, "asciidoc::unclosed-block", "table is not closed");
                }
                self.end_table(src, *table, out);
            }
        }
    }

    pub(crate) fn inlines<'s>(
        &mut self,
        src: Src<'s>,
        range: Range<usize>,
        newlines: Newlines,
        lines: bool,
        out: &mut dyn Sink<'s>,
    ) {
        let context = Context::new(&self.attrs, newlines, lines);
        let mut notes = Notes::default();
        scan(
            src.get(range.clone()),
            range.start,
            &context,
            out,
            &mut notes,
        );
        for range in notes.actions {
            self.warn(
                range,
                "asciidoc::unsupported",
                "counters and attributes set in the text are not evaluated",
            );
        }
    }

    fn end_paragraph<'s>(&mut self, src: Src<'s>, paragraph: Paragraph, out: &mut dyn Sink<'s>) {
        let Paragraph {
            block_start,
            text,
            style,
            form,
            attrs,
            is_item_text,
            ..
        } = paragraph;
        let end = text.end;
        let span = Span::new(block_start, end);
        let hard = attrs.as_ref().is_some_and(|a| a.has_option("hardbreaks"));
        let mut newlines = if hard { Newlines::Hard } else { Newlines::Soft };
        let has_style = attrs.as_ref().is_some_and(|a| a.style.is_some());
        let block = match style {
            Style::Paragraph
                if !is_item_text
                    && !has_style
                    && quoted_paragraph(src.get(text.clone())).is_some() =>
            {
                self.quoted_paragraph(src, text, attrs, span, newlines, out);
                return;
            }
            Style::Paragraph => {
                let block = Block::Paragraph {
                    inlines: Vec::new(),
                    attrs,
                    span: at(block_start),
                };
                self.open(block, out);
                self.inlines(src, text, newlines, true, out);
                out.close(span);
                return;
            }
            Style::MarkdownQuote => {
                self.markdown_quote(src, text, attrs, span, out);
                return;
            }
            Style::Div(kind) => Block::Div {
                kind,
                children: Vec::new(),
                form,
                attrs,
                span: at(block_start),
            },
            Style::Quote {
                verse,
                attribution,
                citation,
            } => {
                if verse {
                    newlines = Newlines::Keep;
                }
                Block::Blockquote {
                    children: Vec::new(),
                    attribution,
                    citation,
                    verse,
                    form,
                    attrs,
                    span: at(block_start),
                }
            }
            style => {
                let content = match &form {
                    BlockForm::Indented(indent) => {
                        let lines = src.get(text).split('\n').map(|line| {
                            let line = line.strip_suffix('\r').unwrap_or(line);
                            line.strip_prefix(indent.as_str()).unwrap_or(line)
                        });
                        Cow::Owned(lines.collect::<Vec<_>>().join("\n"))
                    }
                    _ => normalize_newlines(src.get(text)),
                };
                self.verbatim_block(style, content, form, attrs, span, out);
                return;
            }
        };
        self.open(block, out);
        let lines = newlines != Newlines::Keep;
        self.plain_paragraph(src, text, newlines, lines, out);
        out.close(span);
    }

    /// A paragraph without attributes, as the content of another block.
    fn plain_paragraph<'s>(
        &mut self,
        src: Src<'s>,
        text: Range<usize>,
        newlines: Newlines,
        lines: bool,
        out: &mut dyn Sink<'s>,
    ) {
        let span = Span::new(text.start, text.end);
        out.open_block(Block::Paragraph {
            inlines: Vec::new(),
            attrs: None,
            span: at(text.start),
        });
        self.inlines(src, text, newlines, lines, out);
        out.close(span);
    }

    /// `"text"` with a line `-- attribution, source` after it.
    fn quoted_paragraph<'s>(
        &mut self,
        src: Src<'s>,
        text: Range<usize>,
        attrs: Attrs,
        span: Span,
        newlines: Newlines,
        out: &mut dyn Sink<'s>,
    ) {
        let Some((quote, credit)) = quoted_paragraph(src.get(text.clone())) else {
            return;
        };
        let (attribution, citation) = split_credit(credit);
        let block = Block::Blockquote {
            children: Vec::new(),
            attribution,
            citation,
            verse: false,
            form: BlockForm::Quoted,
            attrs,
            span: at(span.start),
        };
        self.open(block, out);
        let quote = text.start + quote.start..text.start + quote.end;
        self.plain_paragraph(src, quote, newlines, true, out);
        out.close(span);
    }

    /// Lines that start with `>`, whose rest is parsed as a document of its own.
    fn markdown_quote<'s>(
        &mut self,
        src: Src<'s>,
        text: Range<usize>,
        attrs: Attrs,
        span: Span,
        out: &mut dyn Sink<'s>,
    ) {
        let mut content = String::new();
        let mut map = SpanMap::default();
        let mut start = text.start;
        let mut credit = None;
        let mut lines = src.get(text).split('\n').peekable();
        while let Some(line) = lines.next() {
            let own = match line.strip_prefix("> ") {
                Some(own) => own,
                None if line.trim_ascii_end() == ">" => "",
                None => line,
            };
            if lines.peek().is_none()
                && let Some(line) = own.strip_prefix("-- ")
            {
                credit = Some(line);
                break;
            }
            map.push(content.len(), start + line.len() - own.len());
            content.push_str(own);
            content.push('\n');
            start += line.len() + 1;
        }
        let (attribution, citation) = credit.map_or((None, None), split_credit);
        let block = Block::Blockquote {
            children: Vec::new(),
            attribution,
            citation,
            verse: false,
            form: BlockForm::Markdown,
            attrs,
            span: at(span.start),
        };
        self.open(block, out);
        self.rewritten(&content, &map, out, |machine, src, out| {
            machine.nested(src, 0..content.trim_ascii_end().len(), out);
        });
        out.close(span);
    }

    /// Run `parse` on text made from the source, with its positions mapped back.
    pub(crate) fn rewritten(
        &mut self,
        text: &str,
        map: &SpanMap,
        out: &mut dyn Sink<'_>,
        parse: impl for<'x> FnOnce(&mut Machine, Src<'x>, &mut dyn Sink<'x>),
    ) {
        let known = self.diagnostics.len();
        let last_end = self.last_end;
        parse(
            self,
            Src { text, base: 0 },
            &mut Rebased { inner: out, map },
        );
        self.last_end = last_end;
        for diagnostic in &mut self.diagnostics[known..] {
            diagnostic.span = map.span(diagnostic.span);
        }
    }

    fn end_verbatim<'s>(
        &mut self,
        src: Src<'s>,
        verbatim: Verbatim,
        closed: bool,
        out: &mut dyn Sink<'s>,
    ) {
        let start = verbatim.block_start;
        let range = verbatim.content_start
            ..verbatim
                .content_end
                .unwrap_or(verbatim.content_start)
                .max(verbatim.content_start);
        let raw = if range.is_empty() {
            ""
        } else {
            src.get(range.clone())
        };
        let end = if closed {
            self.last_end
        } else {
            self.warn(
                start..range.end.min(self.last_end.max(start)),
                "asciidoc::unclosed-block",
                "delimited block is not closed",
            );
            self.last_end.max(start)
        };
        let span = Span::new(start, end);
        let form = BlockForm::Delimited(verbatim.delimiter);
        let attrs = verbatim.attrs;
        if let Style::Quote {
            verse,
            attribution,
            citation,
        } = verbatim.style
        {
            let block = Block::Blockquote {
                children: Vec::new(),
                attribution,
                citation,
                verse,
                form,
                attrs,
                span: at(start),
            };
            self.open(block, out);
            let text = raw.trim_ascii_end();
            let skipped = text.len() - text.trim_start_matches(['\n', '\r']).len();
            let text = range.start + skipped..range.start + text.len();
            if !text.is_empty() {
                self.plain_paragraph(src, text, Newlines::Keep, false, out);
            }
            out.close(span);
            return;
        }
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let content = normalize_newlines(raw);
        self.verbatim_block(verbatim.style, content, form, attrs, span, out);
    }

    fn verbatim_block<'s>(
        &mut self,
        style: Style,
        content: Cow<'s, str>,
        form: BlockForm,
        attrs: Attrs,
        span: Span,
        out: &mut dyn Sink<'s>,
    ) {
        let block = match style {
            Style::Code { literal, language } => {
                self.begin(span.start, out);
                let block = Block::CodeBlock {
                    content: String::new(),
                    language,
                    literal,
                    form,
                    attrs,
                    span,
                };
                out.code_block(block, content);
                return;
            }
            Style::Math(flavor) => Block::MathBlock {
                content: content.into_owned(),
                flavor: Some(flavor),
                form,
                attrs,
                span,
            },
            Style::Comment => Block::Comment {
                text: content.into_owned(),
                form,
                attrs,
                span,
            },
            _ => Block::RawBlock {
                format: "html".to_string(),
                content: content.into_owned(),
                form,
                attrs,
                span,
            },
        };
        self.single(block, out);
    }

    // ── Metadata ──────────────────────────────────────────────────────────────

    fn add_metadata(&mut self, line: Line<'_>, continuation: bool) {
        self.metadata.start.get_or_insert(line.start);
        self.metadata.lines.push(line.start..line.end);
        self.last_end = line.end;
        self.continuation = continuation;
    }

    fn take_metadata(&mut self, start: usize) -> (usize, BlockAttrs) {
        let metadata = std::mem::take(&mut self.metadata);
        (metadata.start.unwrap_or(start), metadata.attrs)
    }

    /// Emit metadata lines that no block follows.
    fn flush_metadata<'s>(&mut self, src: Src<'s>, out: &mut dyn Sink<'s>) {
        let metadata = std::mem::take(&mut self.metadata);
        let (Some(first), Some(last)) = (metadata.lines.first(), metadata.lines.last()) else {
            return;
        };
        let range = first.start..last.end;
        let lines: Vec<&str> = metadata.lines.iter().map(|l| src.get(l.clone())).collect();
        let source = lines.join("\n");
        self.warn(
            range.clone(),
            "asciidoc::orphan-attributes",
            "block attributes without a block",
        );
        let span = Span::new(range.start, range.end);
        self.single(Block::OrphanAttributes { source, span }, out);
    }

    fn end_entry(&mut self, entry: Entry, out: &mut dyn Sink<'_>) {
        let (name, value) = match entry.name.strip_prefix('!') {
            Some(name) => (name.to_string(), None),
            None => match entry.name.strip_suffix('!') {
                Some(name) => (name.to_string(), None),
                None => (entry.name, Some(entry.value)),
            },
        };
        define(&mut self.attrs, &name, value.as_deref());
        let span = Span::new(entry.start, self.last_end.max(entry.start));
        self.single(Block::Attribute { name, value, span }, out);
    }

    fn continue_entry(&mut self, mut entry: Entry, line: Line<'_>, out: &mut dyn Sink<'_>) {
        let text = line.text.trim_ascii_start();
        if text.is_empty() {
            self.end_entry(entry, out);
            self.blank_lines = 1;
            self.header = Header::None;
            return;
        }
        self.last_end = line.end;
        let (text, more) = continued_value(text);
        if !entry.value.is_empty() {
            entry.value.push(' ');
        }
        entry.value.push_str(text);
        if more {
            self.entry = Some(entry);
        } else {
            self.end_entry(entry, out);
        }
    }

    // ── Block starts ──────────────────────────────────────────────────────────

    fn start_block<'s>(&mut self, src: Src<'s>, line: Line<'s>, out: &mut dyn Sink<'s>) {
        let text = line.text;
        let blank = self.blank_lines;
        if text.is_empty() {
            self.blank_lines += 1;
            self.continuation = false;
            self.header = Header::None;
            return;
        }
        self.blank_lines = 0;
        let attached = std::mem::take(&mut self.continuation);
        let block_delimiter = delimiter(text).filter(|d| self.fits(*d));
        if self.in_item() {
            if text == "+" {
                self.continue_item(src, blank, out);
                self.last_end = line.end;
                return;
            }
            if let Some(item) = list_line(text).filter(|item| self.continues_lists(item)) {
                self.list_item(src, line, item, out);
                return;
            }
            let is_metadata = is_attribute_line(text)
                || comment_line(text).is_some()
                || parse_directive(text).is_some();
            if !attached && block_delimiter.is_none() && self.description_is_empty() && !is_metadata
            {
                let start = line.end - text.trim_ascii_start().len();
                self.start_item_text(start..line.end);
                return;
            }
            if !attached && blank > 0 && !text.starts_with([' ', '\t']) {
                let base = self.list_base();
                self.close_to(src, base, out);
            } else if !attached && block_delimiter.is_some() {
                // The metadata lines describe the block that ends the list.
                let metadata = std::mem::take(&mut self.metadata);
                let base = self.list_base();
                self.close_to(src, base, out);
                self.metadata = metadata;
            }
        }

        let own_span = Span::new(line.start, line.end);
        if let Some(comment) = comment_line(text) {
            let block = Block::Comment {
                text: comment.to_string(),
                form: BlockForm::Prefixed,
                attrs: None,
                span: own_span,
            };
            self.single(block, out);
            self.continuation = attached;
            return;
        }
        if let Some((name, target, content)) = parse_directive(text) {
            let block = Block::Directive {
                name: name.to_string(),
                target: target.to_string(),
                text: content.to_string(),
                span: own_span,
            };
            self.single(block, out);
            self.continuation = attached;
            return;
        }
        if let Some((name, value)) = attribute_entry(text) {
            let (value, more) = continued_value(value);
            let entry = Entry {
                name: name.to_string(),
                value: value.to_string(),
                start: line.start,
            };
            self.last_end = line.end;
            self.continuation = attached;
            if more {
                self.entry = Some(entry);
            } else {
                self.end_entry(entry, out);
            }
            return;
        }
        if self.header != Header::None && is_header_line(text) {
            let text = text.to_string();
            let span = own_span;
            let block = if self.header == Header::ExpectAuthor {
                self.header = Header::ExpectRevision;
                Block::Author { text, span }
            } else {
                self.header = Header::None;
                Block::Revision { text, span }
            };
            self.single(block, out);
            return;
        }
        self.header = Header::None;
        if let Some((id, reftext)) = block_anchor(text) {
            if !id.is_empty() {
                self.metadata.attrs.id = Some(id.to_string());
            }
            if let Some(reftext) = reftext {
                let named = &mut self.metadata.attrs.rest.named;
                named.push(("reftext".to_string(), reftext.to_string()));
            }
            self.add_metadata(line, attached);
            return;
        }
        if is_attribute_line(text) {
            let list = &text[1..text.len() - 1];
            let known_subs = self.metadata.attrs.rest.get("subs").is_some();
            self.metadata.attrs.merge(list);
            let range = line.start..line.end;
            if resolve_references(list, &self.attrs) != list {
                self.warn(
                    range.clone(),
                    "asciidoc::unsupported",
                    "attribute references in block attributes are not replaced",
                );
            }
            if !known_subs && self.metadata.attrs.rest.get("subs").is_some() {
                self.warn(
                    range,
                    "asciidoc::unsupported",
                    "the subs attribute is not applied",
                );
            }
            self.add_metadata(line, attached);
            return;
        }
        if let Some(title) = block_title(text) {
            self.metadata.attrs.title = Some(title.to_string());
            self.add_metadata(line, attached);
            return;
        }

        let discrete = matches!(
            self.metadata.attrs.style.as_deref(),
            Some("discrete" | "float")
        );
        if (self.depth() == 0 || discrete)
            && let Some((level, marker, title)) = heading(text)
        {
            let (block_start, attrs) = self.take_metadata(line.start);
            let title = line.start + title.start..line.start + title.end;
            self.last_end = line.end;
            self.heading(src, level, marker, boxed(attrs), block_start, title, out);
            return;
        }
        self.leading = !std::mem::replace(&mut self.started, true);
        if let Some(found) = block_delimiter {
            self.open_delimited(line, found, out);
            return;
        }
        self.warn_too_deep(line);
        if is_rule(text) || (text.len() >= 3 && text.bytes().all(|b| b == b'<')) {
            let (start, attrs) = self.take_metadata(line.start);
            let attrs = boxed(attrs);
            let span = Span::new(start, line.end);
            let block = if text.starts_with('<') {
                Block::PageBreak { attrs, span }
            } else {
                Block::HorizontalRule {
                    marker: text.to_string(),
                    attrs,
                    span,
                }
            };
            self.single(block, out);
            return;
        }
        if let Some((name, target, content)) = block_macro(text) {
            let (start, attrs) = self.take_metadata(line.start);
            let attrs = boxed(attrs);
            let span = Span::new(start, line.end);
            let block = if name == "image" {
                let mut image = crate::attrs::image(target, &unescape_brackets(content));
                if let Cow::Owned(resolved) = resolve_references(target, &self.attrs) {
                    image.resolved = Some(resolved);
                }
                Block::Figure { image, attrs, span }
            } else {
                Block::Macro {
                    name: name.to_string(),
                    target: target.to_string(),
                    text: content.to_string(),
                    attrs,
                    span,
                }
            };
            self.single(block, out);
            return;
        }
        if let Some(item) = list_line(text).filter(|item| self.sibling_or_fits(item)) {
            self.list_item(src, line, item, out);
            return;
        }

        let (block_start, mut attrs) = self.take_metadata(line.start);
        let content = text.trim_start_matches([' ', '\t']);
        let indent = text.len() - content.len();
        if indent > 0 && attrs.style.is_none() {
            let style = Style::Code {
                literal: true,
                language: None,
            };
            self.start_paragraph(block_start, line.start..line.end, style, boxed(attrs));
            if let Leaf::Paragraph(paragraph) = &mut self.leaf {
                paragraph.form = BlockForm::Indented(text[..indent].to_string());
            }
            return;
        }
        let start = line.start + indent;
        if attrs.style.is_none() && text.starts_with("> ") {
            let style = if self.depth() + NESTED_DEPTH < MAX_DEPTH {
                Style::MarkdownQuote
            } else {
                let range = line.start..line.end;
                self.warn(range, "asciidoc::too-deep", "quotes are nested too deeply");
                Style::Paragraph
            };
            self.start_paragraph(block_start, start..line.end, style, boxed(attrs));
            return;
        }
        if attrs.style.is_none()
            && let Some((name, rest)) = content.split_once(':')
            && is_admonition(name)
            && rest.starts_with([' ', '\t'])
        {
            let kind = DivKind::Admonition(name.to_string());
            let start = line.end - rest.trim_ascii_start().len();
            self.start_paragraph(block_start, start..line.end, Style::Div(kind), boxed(attrs));
            if let Leaf::Paragraph(paragraph) = &mut self.leaf {
                paragraph.form = BlockForm::Prefixed;
            }
            return;
        }
        let style = resolve_style(Base::Paragraph, &mut attrs);
        self.start_paragraph(block_start, start..line.end, style, boxed(attrs));
    }

    fn start_paragraph(
        &mut self,
        block_start: usize,
        text: Range<usize>,
        style: Style,
        attrs: Attrs,
    ) {
        self.last_end = text.end;
        self.leaf = Leaf::Paragraph(Paragraph {
            block_start,
            text,
            lines: 1,
            style,
            form: BlockForm::Paragraph,
            attrs,
            is_item_text: false,
        });
    }

    /// Start the text after a list marker.
    fn start_item_text(&mut self, text: Range<usize>) {
        self.start_paragraph(text.start, text, Style::Paragraph, None);
        if let Leaf::Paragraph(paragraph) = &mut self.leaf {
            paragraph.is_item_text = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn heading<'s>(
        &mut self,
        src: Src<'s>,
        level: usize,
        marker: HeadingMarker,
        attrs: Attrs,
        block_start: usize,
        title: Range<usize>,
        out: &mut dyn Sink<'s>,
    ) {
        if level == 1 && !self.started && self.depth() == 0 {
            self.header = Header::ExpectAuthor;
        }
        self.started = true;
        let block = Block::Heading {
            level,
            inlines: Vec::new(),
            marker,
            attrs,
            span: at(block_start),
        };
        self.open(block, out);
        self.inlines(src, title, Newlines::Soft, false, out);
        out.close(Span::new(block_start, self.last_end));
    }

    fn open_delimited<'s>(&mut self, line: Line<'s>, found: Delimiter<'s>, out: &mut dyn Sink<'s>) {
        let (block_start, mut attrs) = self.take_metadata(line.start);
        self.last_end = line.end;
        let context = match found {
            Delimiter::Table => {
                self.open_table(line, block_start, boxed(attrs), out);
                return;
            }
            Delimiter::Fence(language) => {
                let language = Some(language.to_string()).filter(|l| !l.is_empty());
                self.leaf = Leaf::Verbatim(Verbatim {
                    block_start,
                    delimiter: "```".to_string(),
                    content_start: line.full_end + 1,
                    content_end: None,
                    style: Style::Code {
                        literal: false,
                        language,
                    },
                    attrs: boxed(attrs),
                });
                return;
            }
            Delimiter::Block(context) => context,
        };
        let style = resolve_style(context, &mut attrs);
        let attrs = boxed(attrs);
        let form = BlockForm::Delimited(line.text.to_string());
        let span = at(block_start);
        let block = match style {
            Style::Div(kind) => Block::Div {
                kind,
                children: Vec::new(),
                form,
                attrs,
                span,
            },
            Style::Quote {
                verse: false,
                attribution,
                citation,
            } => Block::Blockquote {
                children: Vec::new(),
                attribution,
                citation,
                verse: false,
                form,
                attrs,
                span,
            },
            style => {
                self.leaf = Leaf::Verbatim(Verbatim {
                    block_start,
                    delimiter: line.text.to_string(),
                    content_start: line.full_end + 1,
                    content_end: None,
                    style,
                    attrs,
                });
                return;
            }
        };
        self.open(block, out);
        self.containers.push(Container::Delimited {
            delimiter: line.text.to_string(),
            start: block_start,
        });
    }

    fn open_table<'s>(
        &mut self,
        line: Line<'s>,
        block_start: usize,
        attrs: Attrs,
        out: &mut dyn Sink<'s>,
    ) {
        let (table, is_cut) = Table::new(line.text, block_start, attrs.as_deref());
        if is_cut {
            self.warn(
                block_start..line.end,
                "asciidoc::too-many",
                "columns repeated more than 1000 times are cut",
            );
        }
        let block = Block::Table {
            rows: Vec::new(),
            delimiter: line.text.to_string(),
            attrs,
            span: at(block_start),
        };
        self.open(block, out);
        self.leaf = Leaf::Table(Box::new(table));
    }

    fn table_line<'s>(&mut self, src: Src<'s>, line: Line<'s>, out: &mut dyn Sink<'s>) {
        if let Leaf::Table(mut table) = std::mem::replace(&mut self.leaf, Leaf::None) {
            table.line(self, src, line, out);
            self.leaf = Leaf::Table(table);
        }
    }

    fn end_table<'s>(&mut self, src: Src<'s>, table: Table, out: &mut dyn Sink<'s>) {
        let start = table.block_start;
        table.finish(self, src, out);
        out.close(Span::new(start, self.last_end.max(start)));
    }

    /// Parse the content of a table cell or quote as a document of its own.
    pub(crate) fn nested<'s>(&mut self, src: Src<'s>, range: Range<usize>, out: &mut dyn Sink<'s>) {
        let mut machine = Machine::new();
        machine.outer_depth = self.depth() + NESTED_DEPTH;
        std::mem::swap(&mut machine.attrs, &mut self.attrs);
        let mut at = range.start;
        machine.last_end = at;
        while at < range.end {
            let rest = src.get(at..range.end);
            let end = rest.find('\n').map_or(range.end, |n| at + n);
            machine.line(src, at, end, out);
            at = end + 1;
        }
        machine.finish(src, out);
        std::mem::swap(&mut machine.attrs, &mut self.attrs);
        self.diagnostics.append(&mut machine.diagnostics);
    }

    // ── Lists ─────────────────────────────────────────────────────────────────

    /// Whether a block with this delimiter may open at the current depth.
    fn fits(&self, found: Delimiter<'_>) -> bool {
        let nests = matches!(
            found,
            Delimiter::Table
                | Delimiter::Block(Base::Example | Base::Sidebar | Base::Quote | Base::Open)
        );
        !nests || self.depth() < MAX_DEPTH
    }

    /// Report a line that would open a block or list if it weren't too deep.
    fn warn_too_deep(&mut self, line: Line<'_>) {
        let is_too_deep = delimiter(line.text).is_some_and(|found| !self.fits(found))
            || self.depth() + 2 > MAX_DEPTH
                && list_line(line.text).is_some_and(|item| !self.sibling_or_fits(&item));
        if is_too_deep {
            self.warn(
                line.start..line.end,
                "asciidoc::too-deep",
                "blocks are nested too deeply; the line is kept as text",
            );
        }
    }

    fn sibling(&self, item: &ListLine<'_>) -> Option<usize> {
        let base = self.list_base();
        self.containers[base..]
            .iter()
            .rposition(|container| match (container, &item.kind) {
                (Container::List { kind, .. }, LineKind::Item(own)) => kind == own,
                (Container::DefinitionList { marker, .. }, LineKind::Term(_)) => {
                    marker == item.marker
                }
                _ => false,
            })
            .map(|index| base + index)
    }

    /// A list line deeper than the limit is text.
    fn sibling_or_fits(&self, item: &ListLine<'_>) -> bool {
        self.depth() + 2 <= MAX_DEPTH || self.sibling(item).is_some()
    }

    /// Whether the line adds to the open lists. As in Asciidoctor, a callout list
    /// doesn't nest in another list on its own.
    fn continues_lists(&self, item: &ListLine<'_>) -> bool {
        let is_callout = matches!(item.kind, LineKind::Item(ListKind::Callout));
        self.sibling_or_fits(item) && (!is_callout || self.sibling(item).is_some())
    }

    /// Handle a `+` line: attach to the current item, or, going up one level
    /// for each blank line in front, to one that contains it.
    fn continue_item<'s>(&mut self, src: Src<'s>, blank_lines: usize, out: &mut dyn Sink<'s>) {
        self.flush_metadata(src, out);
        let base = self.list_base();
        // An item and its list are two containers.
        let levels = (self.containers.len() - base) / 2;
        let up = blank_lines.min(levels.saturating_sub(1));
        self.close_to(src, self.containers.len() - 2 * up, out);
        self.continuation = true;
    }

    fn list_item<'s>(
        &mut self,
        src: Src<'s>,
        line: Line<'s>,
        item: ListLine<'s>,
        out: &mut dyn Sink<'s>,
    ) {
        self.started = true;
        match self.sibling(&item) {
            Some(index) => self.close_to(src, index + 1, out),
            None => {
                let (start, attrs) = self.take_metadata(line.start);
                let attrs = boxed(attrs);
                let marker = item.marker.to_string();
                match &item.kind {
                    LineKind::Item(kind) => {
                        let block = Block::List {
                            ordered: !matches!(kind, ListKind::Bullet(_)),
                            marker,
                            items: Vec::new(),
                            attrs,
                            span: at(start),
                        };
                        self.open(block, out);
                        self.containers.push(Container::List {
                            kind: kind.clone(),
                            start,
                        });
                    }
                    LineKind::Term(_) => {
                        let block = Block::DefinitionList {
                            marker: marker.clone(),
                            items: Vec::new(),
                            attrs,
                            span: at(start),
                        };
                        self.open(block, out);
                        self.containers
                            .push(Container::DefinitionList { marker, start });
                    }
                }
            }
        }
        self.last_end = line.end;
        let mut content = line.start + item.content;
        match item.kind {
            LineKind::Item(kind) => {
                let start = line.end - line.text.trim_ascii_start().len();
                let mut checked = None;
                if matches!(kind, ListKind::Bullet(_)) {
                    let text = &line.text[item.content..];
                    let state = match text.as_bytes() {
                        [b'[', b' ', b']', b' ' | b'\t', ..] => Some(false),
                        [b'[', b'x' | b'*', b']', b' ' | b'\t', ..] => Some(true),
                        _ => None,
                    };
                    if state.is_some() {
                        checked = state;
                        content = line.end - text[3..].trim_ascii_start().len();
                    }
                }
                out.open_item(checked, at(start));
                self.containers.push(Container::Item { start });
            }
            LineKind::Term(term) => {
                let term = line.start + term.start..line.start + term.end;
                let span = Span::new(term.start, term.end);
                out.open_term(at(term.start));
                self.inlines(src, term, Newlines::Soft, false, out);
                out.close(span);
                self.containers.push(Container::Description { start: None });
            }
        }
        if content < line.end {
            self.start_item_text(content..line.end);
        }
    }
}

/// The span of a block that starts at `start` and whose end isn't known yet.
fn at(start: usize) -> Span {
    Span::new(start, start)
}

/// Ranges of the text and the attribution of `"text"`, `-- attribution`.
pub(crate) fn quoted_paragraph(text: &str) -> Option<(Range<usize>, &str)> {
    let (quote, last) = text.strip_prefix('"')?.rsplit_once('\n')?;
    let credit = last.strip_prefix("-- ")?;
    let quote = quote.trim_ascii_end().strip_suffix('"')?;
    (!quote.is_empty()).then_some((1..1 + quote.len(), credit))
}

/// Whether a line after the document title can be the author or revision.
pub(crate) fn is_header_line(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphanumeric() || c == '{')
}

/// Whether a paragraph with these attributes stays a paragraph.
pub(crate) fn keeps_paragraph(attrs: &BlockAttrs) -> bool {
    matches!(
        resolve_style(Base::Paragraph, &mut attrs.clone()),
        Style::Paragraph
    )
}

/// Split `attribution, source`.
pub(crate) fn split_credit(credit: &str) -> (Option<String>, Option<String>) {
    let (attribution, citation) = match credit.trim_ascii().split_once(", ") {
        Some((attribution, citation)) => (attribution, citation),
        None => (credit.trim_ascii(), ""),
    };
    let filled = |text: &str| Some(text.to_string()).filter(|text| !text.is_empty());
    (filled(attribution), filled(citation))
}

fn boxed(attrs: BlockAttrs) -> Attrs {
    (!attrs.is_empty()).then(|| Box::new(attrs))
}

// ── Document attributes ───────────────────────────────────────────────────────

/// Longest value for which references inside it are resolved, since entries
/// that refer to each other can otherwise grow exponentially.
const MAX_RESOLVED: usize = 4096;

/// Record an attribute entry, resolving the references in its value.
pub(crate) fn define(attrs: &mut DocAttrs, name: &str, value: Option<&str>) {
    let key: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        .collect::<String>()
        .to_lowercase();
    let Some(value) = value else {
        attrs.remove(&key);
        return;
    };
    let value = attribute(&resolve_references(value, attrs));
    attrs.insert(key, value);
}

/// Replace references to defined attributes by their values. The result is
/// borrowed if there are none.
pub(crate) fn resolve_references<'v>(value: &'v str, attrs: &DocAttrs) -> Cow<'v, str> {
    if value.len() > MAX_RESOLVED || !value.contains('{') {
        return Cow::Borrowed(value);
    }
    let mut out = String::new();
    let mut found = false;
    let mut rest = value;
    while let Some(open) = rest.find('{') {
        let name_end = rest[open..].find('}').map(|n| open + n);
        let known = name_end.and_then(|end| {
            let known = attrs.get(&rest[open + 1..end].to_lowercase())?;
            Some((end, known))
        });
        match known {
            Some((end, known)) => {
                found = true;
                out.push_str(&rest[..open]);
                out.push_str(&known.value);
                rest = &rest[end + 1..];
            }
            None => {
                out.push_str(&rest[..open + 1]);
                rest = &rest[open + 1..];
            }
        }
        if out.len() > MAX_RESOLVED {
            return Cow::Borrowed(value);
        }
    }
    if !found {
        return Cow::Borrowed(value);
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// `:name: value`, with the `!` of an entry that unsets still in the name.
pub(crate) fn attribute_entry(text: &str) -> Option<(&str, &str)> {
    let (name, value) = text.strip_prefix(':')?.split_once(':')?;
    let first = name.strip_prefix('!').unwrap_or(name).chars().next()?;
    let valid = (first.is_alphanumeric() || first == '_')
        && (value.is_empty() || value.starts_with([' ', '\t']));
    valid.then(|| (name, value.trim_ascii_start()))
}

/// Strip the backslash that continues a value on the next line.
pub(crate) fn continued_value(value: &str) -> (&str, bool) {
    match value.strip_suffix('\\') {
        Some(rest) if rest.is_empty() || rest.ends_with([' ', '\t']) => {
            (rest.trim_ascii_end(), true)
        }
        _ => (value, false),
    }
}

// ── Styles ────────────────────────────────────────────────────────────────────

/// What a block is before its style is applied.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Base {
    Paragraph,
    Open,
    Listing,
    Literal,
    Example,
    Sidebar,
    Quote,
    Pass,
    Comment,
}

pub(crate) fn is_admonition(name: &str) -> bool {
    matches!(name, "NOTE" | "TIP" | "IMPORTANT" | "WARNING" | "CAUTION")
}

/// Apply the block style, moving what `Style` has fields for out of `attrs`.
/// A style that doesn't apply to the block is left alone.
fn resolve_style(context: Base, attrs: &mut BlockAttrs) -> Style {
    use Base::*;
    fn take(attrs: &mut BlockAttrs, index: usize, name: &str) -> Option<String> {
        let positional = &mut attrs.rest.positional;
        let value = positional.get_mut(index).map(std::mem::take);
        while positional.last().is_some_and(String::is_empty) {
            positional.pop();
        }
        attrs
            .rest
            .take(name)
            .or(value)
            .filter(|value| !value.is_empty())
    }
    let any = matches!(context, Paragraph | Open);
    let style = attrs.style.take();
    let name = style.as_deref().unwrap_or("");
    match name {
        _ if is_admonition(name) && (any || context == Example) => {
            return Style::Div(DivKind::Admonition(name.to_string()));
        }
        "source" | "listing" | "literal" if any || matches!(context, Listing | Literal) => {
            let mut language = None;
            if name == "source" {
                language = take(attrs, 0, "language");
                if language.is_none() {
                    attrs.style = style.clone();
                }
            }
            let literal = name == "literal";
            return Style::Code { literal, language };
        }
        "quote" | "verse" if any || context == Quote => {
            let citation = take(attrs, 1, "citetitle");
            return Style::Quote {
                verse: name == "verse",
                attribution: take(attrs, 0, "attribution"),
                citation,
            };
        }
        "example" if any || context == Example => return Style::Div(DivKind::Example),
        "sidebar" if any || context == Sidebar => return Style::Div(DivKind::Sidebar),
        "open" if any => return Style::Div(DivKind::Open),
        "abstract" | "partintro" if any => {
            attrs.style = style;
            return Style::Div(DivKind::Open);
        }
        "stem" | "latexmath" | "asciimath" if any || context == Pass => {
            return Style::Math(name.to_string());
        }
        "pass" if any || context == Pass => return Style::Raw,
        "comment" if any || context == Comment => return Style::Comment,
        _ => {}
    }
    attrs.style = style;
    match context {
        Paragraph => Style::Paragraph,
        Open => Style::Div(DivKind::Open),
        Example => Style::Div(DivKind::Example),
        Sidebar => Style::Div(DivKind::Sidebar),
        // `[,ruby]` is short for `[source,ruby]`.
        Listing if attrs.style.is_none() => Style::Code {
            literal: false,
            language: take(attrs, 0, "language"),
        },
        Listing | Literal => Style::Code {
            literal: context == Literal,
            language: None,
        },
        Quote => Style::Quote {
            verse: false,
            citation: take(attrs, 1, "citetitle"),
            attribution: take(attrs, 0, "attribution"),
        },
        Pass => Style::Raw,
        Comment => Style::Comment,
    }
}

// ── Line syntax ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub(crate) enum Delimiter<'s> {
    Block(Base),
    /// ```` ``` ```` and the language after it.
    Fence(&'s str),
    Table,
}

pub(crate) fn delimiter(text: &str) -> Option<Delimiter<'_>> {
    let first = *text.as_bytes().first()?;
    if text == "--" {
        return Some(Delimiter::Block(Base::Open));
    }
    if text.len() < 3 {
        return None;
    }
    let uniform = |bytes: &[u8], byte| bytes.iter().all(|&b| b == byte);
    match first {
        b'|' | b'!' | b',' | b':' => {
            let rest = &text.as_bytes()[1..];
            (rest.len() >= 3 && uniform(rest, b'=')).then_some(Delimiter::Table)
        }
        b'`' => text
            .strip_prefix("```")
            .filter(|language| !language.contains(['`', ' ', '\t']))
            .map(Delimiter::Fence),
        _ => {
            let context = match first {
                b'-' => Base::Listing,
                b'.' => Base::Literal,
                b'=' => Base::Example,
                b'*' => Base::Sidebar,
                b'_' => Base::Quote,
                b'+' => Base::Pass,
                b'/' => Base::Comment,
                _ => return None,
            };
            (text.len() >= 4 && uniform(text.as_bytes(), first))
                .then_some(Delimiter::Block(context))
        }
    }
}

/// `[[id,reftext]]` alone on a line; the id may be empty.
fn block_anchor(text: &str) -> Option<(&str, Option<&str>)> {
    let content = text.strip_prefix("[[")?.strip_suffix("]]")?;
    let (id, reftext) = match content.split_once(',') {
        Some((id, reftext)) => (id, Some(reftext.trim_ascii())),
        None => (content, None),
    };
    let valid = id.is_empty() && reftext.is_none()
        || id.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | ':'))
            && id
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'));
    valid.then_some((id, reftext.filter(|r| !r.is_empty())))
}

/// Whether the line is a block attribute line or block anchor.
pub(crate) fn is_attribute_line(text: &str) -> bool {
    let Some(content) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) else {
        return false;
    };
    match content.chars().next() {
        None => true,
        Some('[') => block_anchor(text).is_some(),
        Some(c) => {
            c.is_alphanumeric() || matches!(c, '_' | '.' | '#' | '%' | '{' | ',' | '"' | '\'')
        }
    }
}

pub(crate) fn block_title(text: &str) -> Option<&str> {
    let title = text.strip_prefix('.')?;
    let first = title.strip_prefix('.').unwrap_or(title).chars().next()?;
    (!matches!(first, ' ' | '\t' | '.')).then_some(title)
}

/// Level, marker and position of the title of a one-line heading.
pub(crate) fn heading(text: &str) -> Option<(usize, HeadingMarker, Range<usize>)> {
    let (mark, marker) = match text.as_bytes().first()? {
        b'=' => (b'=', HeadingMarker::Equals),
        b'#' => (b'#', HeadingMarker::Hash),
        _ => return None,
    };
    let level = text.bytes().take_while(|&b| b == mark).count();
    let rest = &text[level..];
    if level > 6 || !rest.starts_with([' ', '\t']) {
        return None;
    }
    let start = text.len() - rest.trim_ascii_start().len();
    let mut end = text.len();
    if let Some(title) = text[start..].strip_suffix(&text[..level])
        && title.ends_with([' ', '\t'])
        && !title.trim_ascii().is_empty()
    {
        end = start + title.trim_ascii_end().len();
    }
    Some((level, marker, start..end))
}

/// Level of the heading that `underline` makes of `title`.
pub(crate) fn underline_level(title: &str, underline: &str) -> Option<usize> {
    let first = *underline.as_bytes().first()?;
    let level = match first {
        b'=' => 1,
        b'-' => 2,
        b'~' => 3,
        b'^' => 4,
        b'+' => 5,
        _ => return None,
    };
    let valid = underline.bytes().all(|b| b == first)
        && !title.starts_with('.')
        && title.contains(char::is_alphanumeric)
        && title.chars().count().abs_diff(underline.len()) < 2;
    valid.then_some(level)
}

/// `'''` or a Markdown thematic break.
pub(crate) fn is_rule(text: &str) -> bool {
    if text.len() >= 3 && text.bytes().all(|b| b == b'\'') {
        return true;
    }
    let Some(&mark) = text.as_bytes().first() else {
        return false;
    };
    if !matches!(mark, b'-' | b'*' | b'_') {
        return false;
    }
    let gap = text[1..].bytes().take_while(|&b| b == b' ').count();
    text.len() == 3 + 2 * gap
        && text
            .bytes()
            .enumerate()
            .all(|(i, b)| b == if i % (gap + 1) == 0 { mark } else { b' ' })
}

/// `name::target[text]` for the macros defined by the language.
pub(crate) fn block_macro(text: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = text.split_once("::")?;
    if !matches!(name, "image" | "video" | "audio" | "toc") {
        return None;
    }
    let (target, content) = rest.strip_suffix(']')?.split_once('[')?;
    let valid = target.trim_ascii() == target && (name == "toc") == target.is_empty();
    valid.then_some((name, target, content))
}

/// `(name, target, text)` of a preprocessor directive line.
pub(crate) fn parse_directive(text: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = text.split_once("::")?;
    if !matches!(name, "include" | "ifdef" | "ifndef" | "ifeval" | "endif") {
        return None;
    }
    let (target, content) = rest.strip_suffix(']')?.split_once('[')?;
    let valid = if name == "include" {
        !target.is_empty() && target.trim_ascii() == target
    } else {
        !target.contains([' ', '\t'])
    };
    valid.then_some((name, target, content))
}

/// What makes list items siblings.
#[derive(Clone, PartialEq)]
pub(crate) enum ListKind {
    Bullet(String),
    Dots(usize),
    Arabic,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    Callout,
}

pub(crate) enum LineKind {
    Item(ListKind),
    /// Position of the term.
    Term(Range<usize>),
}

pub(crate) struct ListLine<'s> {
    pub kind: LineKind,
    pub marker: &'s str,
    /// Position of the text after the marker.
    pub content: usize,
}

pub(crate) fn ordered_kind(marker: &str) -> Option<ListKind> {
    if let Some(name) = marker.strip_suffix(')') {
        let all = |set: &str| !name.is_empty() && name.chars().all(|c| set.contains(c));
        return if all("ivx") {
            Some(ListKind::LowerRoman)
        } else if all("IVX") {
            Some(ListKind::UpperRoman)
        } else {
            None
        };
    }
    if let Some(number) = marker.strip_prefix('<').and_then(|m| m.strip_suffix('>')) {
        let valid =
            number == "." || !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        return valid.then_some(ListKind::Callout);
    }
    let name = marker.strip_suffix('.')?;
    if name.bytes().all(|b| b == b'.') {
        return Some(ListKind::Dots(marker.len()));
    }
    if name.bytes().all(|b| b.is_ascii_digit()) {
        return Some(ListKind::Arabic);
    }
    match name.as_bytes() {
        [b'a'..=b'z'] => Some(ListKind::LowerAlpha),
        [b'A'..=b'Z'] => Some(ListKind::UpperAlpha),
        _ => None,
    }
}

/// Parse the first line of a list item. `text` has no trailing whitespace.
pub(crate) fn list_line(text: &str) -> Option<ListLine<'_>> {
    let trimmed = text.trim_start_matches([' ', '\t']);
    let indent = text.len() - trimmed.len();
    if let Some(len) = trimmed.find([' ', '\t']) {
        let marker = &trimmed[..len];
        let kind = if marker == "-" || marker == "\u{2022}" || marker.bytes().all(|b| b == b'*') {
            Some(ListKind::Bullet(marker.to_string()))
        } else {
            ordered_kind(marker).filter(|kind| *kind != ListKind::Callout || indent == 0)
        };
        if let Some(kind) = kind {
            return Some(ListLine {
                kind: LineKind::Item(kind),
                marker,
                content: text.len() - trimmed[len..].trim_ascii_start().len(),
            });
        }
    }
    if comment_line(text).is_some() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if !matches!(byte, b':' | b';') {
            at += 1;
            continue;
        }
        let run = bytes[at..].iter().take_while(|&&b| b == byte).count();
        let end = at + run;
        let len = if byte == b':' { run.min(4) } else { run.min(2) };
        let ends = bytes.get(end).is_none_or(|b| matches!(b, b' ' | b'\t'));
        if len >= 2 && ends && end > len {
            let term = trimmed[..end - len].trim_ascii_end().len();
            return Some(ListLine {
                kind: LineKind::Term(indent..indent + term),
                marker: &trimmed[end - len..end],
                content: text.len() - trimmed[end..].trim_ascii_start().len(),
            });
        }
        at = end;
    }
    None
}
