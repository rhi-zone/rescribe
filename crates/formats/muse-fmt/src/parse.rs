//! Builds the AST from the parser's output as it arrives.

use std::borrow::Cow;

use crate::ast::*;
use crate::machine::{Machine, Window};
use crate::sink::Sink;

/// Parse a Muse document. Never fails: malformed markup is kept as text, with
/// a diagnostic.
pub fn parse(input: &[u8]) -> (MuseDoc, Vec<Diagnostic>) {
    let window = Window {
        bytes: input,
        base: 0,
    };
    let mut machine = Machine::default();
    let mut tree = TreeBuilder::default();
    machine.start(&mut tree);
    let mut pos = 0;
    while pos < input.len() {
        let end = crate::scan::line_end(input, pos);
        machine.line(window, pos, end, &mut tree);
        pos = end + 1;
    }
    machine.finish(window, input.len(), &mut tree);
    tree.finish()
}

/// Unfinished nodes. Each list holds the children of what is open, innermost
/// last. Tables and verse don't nest.
pub(crate) struct TreeBuilder {
    doc: MuseDoc,
    diagnostics: Vec<Diagnostic>,
    blocks: Vec<Vec<Block>>,
    inlines: Vec<Vec<Inline>>,
    items: Vec<Vec<ListItem>>,
    definitions: Vec<Vec<DefinitionItem>>,
    lines: Vec<VerseLine>,
    rows: Vec<TableRow>,
    cells: Vec<TableCell>,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        TreeBuilder {
            doc: MuseDoc::default(),
            diagnostics: Vec::new(),
            blocks: vec![Vec::new()],
            inlines: Vec::new(),
            items: Vec::new(),
            definitions: Vec::new(),
            lines: Vec::new(),
            rows: Vec::new(),
            cells: Vec::new(),
        }
    }
}

/// Add to the innermost open list of children.
fn add<T>(stack: &mut [Vec<T>], node: T) {
    if let Some(top) = stack.last_mut() {
        top.push(node);
    }
}

fn take<T>(stack: &mut Vec<Vec<T>>) -> Vec<T> {
    stack.pop().unwrap_or_default()
}

fn string(s: Cow<'_, str>) -> String {
    s.into_owned()
}

impl TreeBuilder {
    pub fn finish(mut self) -> (MuseDoc, Vec<Diagnostic>) {
        self.doc.blocks = take(&mut self.blocks);
        (self.doc, self.diagnostics)
    }

    fn open_blocks(&mut self) {
        self.blocks.push(Vec::new());
    }

    fn open_inlines(&mut self) {
        self.inlines.push(Vec::new());
    }

    fn block(&mut self, block: Block) {
        add(&mut self.blocks, block);
    }

    fn inline(&mut self, inline: Inline) {
        add(&mut self.inlines, inline);
    }

    /// Finish an inline node with the children collected for it.
    fn close(&mut self, node: impl FnOnce(Vec<Inline>) -> Inline) {
        let children = take(&mut self.inlines);
        self.inline(node(children));
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    fn start_document(&mut self) {}
    fn end_document(&mut self, span: Span) {
        self.doc.span = span;
    }
    fn directive(&mut self, name: Cow<'a, str>, value: Cow<'a, str>, span: Span) {
        self.doc.directives.push(Directive {
            name: string(name),
            value: string(value),
            span,
        });
    }

    fn start_paragraph(&mut self) {
        self.open_inlines();
    }
    fn end_paragraph(&mut self, span: Span) {
        let inlines = take(&mut self.inlines);
        self.block(Block::Paragraph { inlines, span });
    }
    fn start_heading(&mut self, _: u8, _: Option<&HeadingAnchor>) {
        self.open_inlines();
    }
    fn end_heading(&mut self, level: u8, anchor: Option<HeadingAnchor>, span: Span) {
        let inlines = take(&mut self.inlines);
        self.block(Block::Heading {
            level,
            anchor,
            inlines,
            span,
        });
    }
    fn start_quote(&mut self, _: BlockSyntax) {
        self.open_blocks();
    }
    fn end_quote(&mut self, syntax: BlockSyntax, span: Span) {
        let children = take(&mut self.blocks);
        self.block(Block::Blockquote {
            syntax,
            children,
            span,
        });
    }
    fn start_center(&mut self, _: BlockSyntax) {
        self.open_blocks();
    }
    fn end_center(&mut self, syntax: BlockSyntax, span: Span) {
        let children = take(&mut self.blocks);
        self.block(Block::CenteredBlock {
            syntax,
            children,
            span,
        });
    }
    fn start_right(&mut self, _: BlockSyntax) {
        self.open_blocks();
    }
    fn end_right(&mut self, syntax: BlockSyntax, span: Span) {
        let children = take(&mut self.blocks);
        self.block(Block::RightBlock {
            syntax,
            children,
            span,
        });
    }
    fn start_region(&mut self, _: &RegionKind) {
        self.open_blocks();
    }
    fn end_region(&mut self, kind: RegionKind, span: Span) {
        let children = take(&mut self.blocks);
        self.block(Block::Region {
            kind,
            children,
            span,
        });
    }
    fn start_verse(&mut self, _: VerseSyntax) {}
    fn end_verse(&mut self, syntax: VerseSyntax, span: Span) {
        let lines = std::mem::take(&mut self.lines);
        self.block(Block::Verse {
            lines,
            syntax,
            span,
        });
    }
    fn start_verse_line(&mut self, _: usize) {
        self.open_inlines();
    }
    fn end_verse_line(&mut self, indent: usize, span: Span) {
        let inlines = take(&mut self.inlines);
        self.lines.push(VerseLine {
            indent,
            inlines,
            span,
        });
    }
    fn start_note(&mut self, _: &Cow<'a, str>, _: bool) {
        self.open_blocks();
    }
    fn end_note(&mut self, label: String, secondary: bool, span: Span) {
        let children = take(&mut self.blocks);
        self.block(Block::FootnoteDef {
            label,
            secondary,
            children,
            span,
        });
    }
    fn start_list(&mut self, _: ListKind, _: usize) {
        self.items.push(Vec::new());
    }
    fn end_list(&mut self, kind: ListKind, indent: usize, span: Span) {
        let items = take(&mut self.items);
        self.block(Block::List {
            kind,
            indent,
            items,
            span,
        });
    }
    fn start_item(&mut self) {
        self.open_blocks();
    }
    fn end_item(&mut self, span: Span) {
        let children = take(&mut self.blocks);
        add(&mut self.items, ListItem { children, span });
    }
    fn start_definitions(&mut self, _: usize) {
        self.definitions.push(Vec::new());
    }
    fn end_definitions(&mut self, indent: usize, span: Span) {
        let items = take(&mut self.definitions);
        self.block(Block::DefinitionList {
            indent,
            items,
            span,
        });
    }
    fn start_term(&mut self) {
        self.open_inlines();
    }
    fn end_term(&mut self, span: Span) {
        let term = take(&mut self.inlines);
        add(
            &mut self.definitions,
            DefinitionItem {
                term,
                descriptions: Vec::new(),
                span,
            },
        );
    }
    fn start_description(&mut self) {
        self.open_blocks();
    }
    fn end_description(&mut self, span: Span) {
        let description = take(&mut self.blocks);
        if let Some(item) = self
            .definitions
            .last_mut()
            .and_then(|items| items.last_mut())
        {
            item.descriptions.push(description);
            item.span.end = span.end;
        }
    }
    fn start_table(&mut self) {}
    fn end_table(&mut self, span: Span) {
        let rows = std::mem::take(&mut self.rows);
        self.block(Block::Table { rows, span });
    }
    fn start_row(&mut self, _: &RowKind) {}
    fn end_row(&mut self, kind: RowKind, span: Span) {
        let cells = std::mem::take(&mut self.cells);
        self.rows.push(TableRow { kind, cells, span });
    }
    fn start_cell(&mut self) {
        self.open_inlines();
    }
    fn end_cell(&mut self, span: Span) {
        let inlines = take(&mut self.inlines);
        self.cells.push(TableCell { inlines, span });
    }
    fn code_block(&mut self, content: Cow<'a, str>, syntax: CodeBlockSyntax, span: Span) {
        self.block(Block::CodeBlock {
            content: string(content),
            syntax,
            span,
        });
    }
    fn src_block(&mut self, lang: Option<String>, content: Cow<'a, str>, span: Span) {
        self.block(Block::SrcBlock {
            lang,
            content: string(content),
            span,
        });
    }
    fn literal_block(
        &mut self,
        style: Option<String>,
        exact: bool,
        content: Cow<'a, str>,
        span: Span,
    ) {
        self.block(Block::LiteralBlock {
            style,
            exact,
            content: string(content),
            span,
        });
    }
    fn comment(&mut self, content: Cow<'a, str>, syntax: CommentSyntax, span: Span) {
        self.block(Block::Comment {
            content: string(content),
            syntax,
            span,
        });
    }
    fn grid_table(&mut self, content: Cow<'a, str>, span: Span) {
        self.block(Block::GridTable {
            content: string(content),
            span,
        });
    }
    fn evaluated_block(&mut self, source: Cow<'a, str>, span: Span) {
        self.block(Block::Evaluated {
            source: string(source),
            span,
        });
    }
    fn horizontal_rule(&mut self, span: Span) {
        self.block(Block::HorizontalRule { span });
    }
    fn page_break(&mut self, span: Span) {
        self.block(Block::PageBreak { span });
    }
    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(string(text), span));
    }
    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak(span));
    }
    fn line_break(&mut self, span: Span) {
        self.inline(Inline::LineBreak(span));
    }
    fn no_break_space(&mut self, span: Span) {
        self.inline(Inline::NonBreakingSpace(span));
    }
    fn start_bold(&mut self, _: MarkupSyntax) {
        self.open_inlines();
    }
    fn end_bold(&mut self, syntax: MarkupSyntax, span: Span) {
        self.close(|children| Inline::Bold(children, syntax, span));
    }
    fn start_italic(&mut self, _: MarkupSyntax) {
        self.open_inlines();
    }
    fn end_italic(&mut self, syntax: MarkupSyntax, span: Span) {
        self.close(|children| Inline::Italic(children, syntax, span));
    }
    fn start_underline(&mut self) {
        self.open_inlines();
    }
    fn end_underline(&mut self, span: Span) {
        self.close(|children| Inline::Underline(children, span));
    }
    fn start_strikethrough(&mut self) {
        self.open_inlines();
    }
    fn end_strikethrough(&mut self, span: Span) {
        self.close(|children| Inline::Strikethrough(children, span));
    }
    fn start_superscript(&mut self) {
        self.open_inlines();
    }
    fn end_superscript(&mut self, span: Span) {
        self.close(|children| Inline::Superscript(children, span));
    }
    fn start_subscript(&mut self) {
        self.open_inlines();
    }
    fn end_subscript(&mut self, span: Span) {
        self.close(|children| Inline::Subscript(children, span));
    }
    fn start_span(&mut self, _: &SpanKind) {
        self.open_inlines();
    }
    fn end_span(&mut self, kind: SpanKind, span: Span) {
        self.close(|children| Inline::Span {
            kind,
            children,
            span,
        });
    }
    fn start_link(&mut self, _: &Cow<'a, str>) {
        self.open_inlines();
    }
    fn end_link(&mut self, url: Cow<'a, str>, span: Span) {
        self.close(|children| Inline::Link {
            url: string(url),
            children,
            span,
        });
    }
    fn start_image(&mut self, _: &Cow<'a, str>, _: Option<&Cow<'a, str>>) {
        self.open_inlines();
    }
    fn end_image(&mut self, src: Cow<'a, str>, options: Option<Cow<'a, str>>, span: Span) {
        self.close(|children| Inline::Image {
            src: string(src),
            options: options.map(string),
            children,
            span,
        });
    }
    fn code(&mut self, content: Cow<'a, str>, syntax: MarkupSyntax, span: Span) {
        self.inline(Inline::Code(string(content), syntax, span));
    }
    fn footnote_ref(&mut self, label: Cow<'a, str>, secondary: bool, span: Span) {
        self.inline(Inline::FootnoteRef {
            label: string(label),
            secondary,
            span,
        });
    }
    fn anchor(&mut self, name: Cow<'a, str>, span: Span) {
        self.inline(Inline::Anchor {
            name: string(name),
            span,
        });
    }
    fn ruby(&mut self, base: Cow<'a, str>, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Ruby {
            base: string(base),
            text: string(text),
            span,
        });
    }
    fn math(&mut self, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Math(string(content), span));
    }
    fn literal(&mut self, style: Option<String>, exact: bool, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Literal {
            style,
            exact,
            content: string(content),
            span,
        });
    }
    fn cite(&mut self, kind: Option<String>, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Cite {
            kind,
            content: string(content),
            span,
        });
    }
    fn evaluated(&mut self, source: Cow<'a, str>, span: Span) {
        self.inline(Inline::Evaluated {
            source: string(source),
            span,
        });
    }
}
