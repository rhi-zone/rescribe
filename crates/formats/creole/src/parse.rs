//! `parse`: builds the AST directly from what the parser recognizes.

use crate::ast::*;
use crate::machine::{Machine, Mark, Sink, Source, decode_lossy};
use std::borrow::Cow;

/// Parse a Creole document. Never fails: malformed markup stays as text and
/// is reported in the diagnostics.
pub fn parse(input: &str) -> (CreoleDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Like [`parse`], reading invalid UTF-8 sequences as U+FFFD. Spans refer to
/// `input`.
pub fn parse_bytes(input: &[u8]) -> (CreoleDoc, Vec<Diagnostic>) {
    let mut machine = Machine::default();
    let mut tree = TreeBuilder::default();
    let mut offset = 0;
    for line in input.split_inclusive(|&b| b == b'\n') {
        feed_line(&mut machine, line, offset, &mut tree);
        offset += line.len();
    }
    machine.finish(&mut tree);
    tree.finish()
}

/// Give the machine one line of raw input, including any `\n`.
pub(crate) fn feed_line<S: for<'l> Sink<'l>>(
    machine: &mut Machine,
    line: &[u8],
    offset: usize,
    sink: &mut S,
) {
    match std::str::from_utf8(line) {
        Ok(text) => machine.line(&Source::new(text, offset), sink),
        Err(_) => {
            let (text, shifts) = decode_lossy(line);
            machine.line(&Source::shifted(&text, offset, &shifts), sink);
        }
    }
}

/// Constructs AST nodes as the machine reports them. Each kind of container
/// has its own stack; the machine's balanced calls keep them in step.
pub(crate) struct TreeBuilder {
    /// Where each open construct started.
    starts: Vec<usize>,
    /// Children of the document and of each open blockquote and list item.
    blocks: Vec<Vec<Block>>,
    /// Content of each open construct that holds inlines.
    inlines: Vec<Vec<Inline>>,
    quotes: Vec<QuoteMarker>,
    lists: Vec<(bool, Vec<ListItem>)>,
    rows: Vec<TableRow>,
    cells: Vec<TableCell>,
    is_header: bool,
    definitions: Vec<DefinitionItem>,
    same_line: bool,
    code_block: String,
    link: (String, LinkSyntax),
    diagnostics: Vec<Diagnostic>,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        TreeBuilder {
            starts: Vec::new(),
            blocks: vec![Vec::new()],
            inlines: Vec::new(),
            quotes: Vec::new(),
            lists: Vec::new(),
            rows: Vec::new(),
            cells: Vec::new(),
            is_header: false,
            definitions: Vec::new(),
            same_line: false,
            code_block: String::new(),
            link: Default::default(),
            diagnostics: Vec::new(),
        }
    }
}

impl TreeBuilder {
    pub fn finish(mut self) -> (CreoleDoc, Vec<Diagnostic>) {
        let doc = CreoleDoc {
            blocks: self.end_blocks(),
        };
        (doc, self.diagnostics)
    }

    fn end_span(&mut self, end: usize) -> Span {
        Span::new(self.starts.pop().unwrap_or(end), end)
    }

    fn start_blocks(&mut self, at: usize) {
        self.starts.push(at);
        self.blocks.push(Vec::new());
    }

    fn end_blocks(&mut self) -> Vec<Block> {
        self.blocks.pop().unwrap_or_default()
    }

    fn start_inlines(&mut self, at: usize) {
        self.starts.push(at);
        self.inlines.push(Vec::new());
    }

    fn end_inlines(&mut self) -> Vec<Inline> {
        self.inlines.pop().unwrap_or_default()
    }

    fn block(&mut self, block: Block) {
        if let Some(blocks) = self.blocks.last_mut() {
            blocks.push(block);
        }
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(inlines) = self.inlines.last_mut() {
            inlines.push(inline);
        }
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start_paragraph(&mut self, at: usize) {
        self.start_inlines(at);
    }
    fn end_paragraph(&mut self, at: usize) {
        let inlines = self.end_inlines();
        let span = self.end_span(at);
        self.block(Block::Paragraph { inlines, span });
    }

    fn heading(&mut self, level: u8, text: Option<(&'a str, Span)>, span: Span) {
        let inlines = text
            .map(|(text, span)| Inline::Text(text.to_string(), span))
            .into_iter()
            .collect();
        self.block(Block::Heading {
            level,
            inlines,
            span,
        });
    }

    fn horizontal_rule(&mut self, span: Span) {
        self.block(Block::HorizontalRule(span));
    }

    fn start_blockquote(&mut self, marker: QuoteMarker, at: usize) {
        self.quotes.push(marker);
        self.start_blocks(at);
    }
    fn end_blockquote(&mut self, at: usize) {
        let children = self.end_blocks();
        let span = self.end_span(at);
        let marker = self.quotes.pop().unwrap_or_default();
        self.block(Block::Blockquote {
            marker,
            children,
            span,
        });
    }

    fn start_list(&mut self, ordered: bool, at: usize) {
        self.starts.push(at);
        self.lists.push((ordered, Vec::new()));
    }
    fn end_list(&mut self, at: usize) {
        let span = self.end_span(at);
        if let Some((ordered, items)) = self.lists.pop() {
            self.block(Block::List {
                ordered,
                items,
                span,
            });
        }
    }
    fn start_list_item(&mut self, at: usize) {
        self.start_blocks(at);
    }
    fn end_list_item(&mut self, at: usize) {
        let blocks = self.end_blocks();
        let span = self.end_span(at);
        if let Some((_, items)) = self.lists.last_mut() {
            items.push(ListItem { blocks, span });
        }
    }

    fn start_table(&mut self, at: usize) {
        self.starts.push(at);
    }
    fn end_table(&mut self, at: usize) {
        let span = self.end_span(at);
        let rows = std::mem::take(&mut self.rows);
        self.block(Block::Table { rows, span });
    }
    fn start_row(&mut self, at: usize) {
        self.starts.push(at);
    }
    fn end_row(&mut self, at: usize) {
        let span = self.end_span(at);
        let cells = std::mem::take(&mut self.cells);
        self.rows.push(TableRow { cells, span });
    }
    fn start_cell(&mut self, is_header: bool, at: usize) {
        self.is_header = is_header;
        self.start_inlines(at);
    }
    fn end_cell(&mut self, at: usize) {
        let inlines = self.end_inlines();
        let span = self.end_span(at);
        self.cells.push(TableCell {
            is_header: self.is_header,
            inlines,
            span,
        });
    }

    fn start_definition_list(&mut self, at: usize) {
        self.starts.push(at);
    }
    fn end_definition_list(&mut self, at: usize) {
        let span = self.end_span(at);
        let items = std::mem::take(&mut self.definitions);
        self.block(Block::DefinitionList { items, span });
    }
    fn start_term(&mut self, at: usize) {
        self.start_inlines(at);
    }
    fn end_term(&mut self, at: usize) {
        let inlines = self.end_inlines();
        let span = self.end_span(at);
        self.definitions.push(DefinitionItem {
            term: DefinitionTerm { inlines, span },
            descs: Vec::new(),
            span,
        });
    }
    fn start_desc(&mut self, same_line: bool, at: usize) {
        self.same_line = same_line;
        self.start_inlines(at);
    }
    fn end_desc(&mut self, at: usize) {
        let inlines = self.end_inlines();
        let span = self.end_span(at);
        // A description always follows a term.
        if let Some(item) = self.definitions.last_mut() {
            item.span.end = at;
            item.descs.push(DefinitionDesc {
                same_line: self.same_line,
                inlines,
                span,
            });
        }
    }

    fn start_code_block(&mut self, at: usize) {
        self.starts.push(at);
    }
    fn code_block_line(&mut self, line: Cow<'a, str>) {
        self.code_block.push_str(&line);
    }
    fn end_code_block(&mut self, at: usize) {
        let span = self.end_span(at);
        let content = std::mem::take(&mut self.code_block);
        self.block(Block::CodeBlock { content, span });
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }
    fn start_mark(&mut self, _: Mark, at: usize) {
        self.start_inlines(at);
    }
    fn end_mark(&mut self, mark: Mark, at: usize) {
        let children = self.end_inlines();
        let span = self.end_span(at);
        self.inline(match mark {
            Mark::Bold => Inline::Bold(children, span),
            Mark::Italic => Inline::Italic(children, span),
            Mark::Monospace => Inline::Monospace(children, span),
            Mark::Superscript => Inline::Superscript(children, span),
            Mark::Subscript => Inline::Subscript(children, span),
            Mark::Underline => Inline::Underline(children, span),
        });
    }
    fn code(&mut self, content: &'a str, span: Span) {
        self.inline(Inline::Code(content.to_string(), span));
    }
    fn start_link(&mut self, url: &'a str, syntax: LinkSyntax, at: usize) {
        // Links don't nest.
        self.link = (url.to_string(), syntax);
        self.start_inlines(at);
    }
    fn end_link(&mut self, at: usize) {
        let children = self.end_inlines();
        let span = self.end_span(at);
        let (url, syntax) = std::mem::take(&mut self.link);
        self.inline(Inline::Link {
            url,
            children,
            syntax,
            span,
        });
    }
    fn image(&mut self, url: &'a str, alt: Option<Cow<'a, str>>, span: Span) {
        self.inline(Inline::Image {
            url: url.to_string(),
            alt: alt.map(Cow::into_owned),
            span,
        });
    }
    fn line_break(&mut self, span: Span) {
        self.inline(Inline::LineBreak(span));
    }
    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak(span));
    }
    fn placeholder(&mut self, content: &'a str, span: Span) {
        self.inline(Inline::Placeholder(content.to_string(), span));
    }
    fn plugin(&mut self, content: &'a str, span: Span) {
        self.inline(Inline::Plugin(content.to_string(), span));
    }

    fn diagnostic(&mut self, span: Span, severity: Severity, code: &'static str, msg: &str) {
        self.diagnostics.push(
            Diagnostic::new(severity, msg)
                .with_span(span)
                .with_code(code),
        );
    }
}
