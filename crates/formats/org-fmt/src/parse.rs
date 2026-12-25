//! `parse`: builds the tree directly from what the block machine reports.

use std::borrow::Cow;

use crate::ast::{
    AffiliatedKeyword, Block, CheckboxState, Diagnostic, Inline, LinkForm, ListItem, ListKind,
    MathDelimiter, OrgDoc, Span, TableCell, TableRow,
};
use crate::block::{Machine, Window};
use crate::decode::{Log, decode};
use crate::sink::{Container, Pairs, Sink, Text};

/// Parse an Org-mode string.
///
/// Never fails: what Org would not recognize is text, and suspicious cases
/// also get a [`Diagnostic`].
pub fn parse_str(input: &str) -> (OrgDoc, Vec<Diagnostic>) {
    run(input, TreeBuilder::default())
}

/// Parse bytes. Invalid UTF-8 sequences become U+FFFD; spans still refer to
/// `input`.
pub(crate) fn parse_bytes(input: &[u8]) -> (OrgDoc, Vec<Diagnostic>) {
    let mut builder = TreeBuilder::default();
    let text = decode(input, &mut builder.log);
    run(&text, builder)
}

fn run(text: &str, mut builder: TreeBuilder) -> (OrgDoc, Vec<Diagnostic>) {
    let mut machine = Machine::new();
    let window = Window::whole(text);
    while machine.advance(&window, &mut builder) {}
    builder.finish()
}

/// A node still being filled. Its span has only a start yet.
enum Partial {
    Block(Block),
    Item(ListItem),
    Tag(Vec<Inline>),
    Row(TableRow),
    Cell(TableCell),
    Caption(AffiliatedKeyword),
    Affiliated {
        keywords: Vec<AffiliatedKeyword>,
        block: Option<Box<Block>>,
        start: usize,
    },
    Inline(Inline),
}

/// Assembles an [`OrgDoc`].
#[derive(Default)]
pub(crate) struct TreeBuilder {
    doc: OrgDoc,
    stack: Vec<Partial>,
    pub log: Log,
}

fn string(s: Text<'_>) -> String {
    s.into_owned()
}

fn optional(s: Option<Text<'_>>) -> Option<String> {
    s.map(Cow::into_owned)
}

fn pairs(pairs: Pairs<'_>) -> Vec<(String, String)> {
    pairs
        .into_iter()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

impl TreeBuilder {
    pub fn finish(self) -> (OrgDoc, Vec<Diagnostic>) {
        (self.doc, self.log.diagnostics)
    }

    fn span(&self, span: Span) -> Span {
        self.log.map_span(span)
    }

    fn block(&mut self, block: Block) {
        match self.stack.last_mut() {
            Some(Partial::Block(parent)) => {
                if let Some(children) = parent.children_mut() {
                    children.push(block);
                }
            }
            Some(Partial::Item(item)) => item.children.push(block),
            Some(Partial::Affiliated { block: slot, .. }) => *slot = Some(Box::new(block)),
            _ => self.doc.blocks.push(block),
        }
    }

    fn inline(&mut self, inline: Inline) {
        let inlines = match self.stack.last_mut() {
            Some(Partial::Block(block)) => block.inlines_mut(),
            Some(Partial::Tag(inlines)) => Some(inlines),
            Some(Partial::Cell(cell)) => Some(&mut cell.inlines),
            Some(Partial::Caption(AffiliatedKeyword::Caption { inlines, .. })) => Some(inlines),
            Some(Partial::Inline(parent)) => parent.children_mut(),
            _ => None,
        };
        if let Some(inlines) = inlines {
            inlines.push(inline);
        }
    }

    fn open_block(&mut self, block: Block) {
        self.stack.push(Partial::Block(block));
    }

    fn open_inline(&mut self, inline: Inline) {
        self.stack.push(Partial::Inline(inline));
    }

    fn row(&mut self, row: TableRow) {
        if let Some(Partial::Block(Block::Table { rows, .. })) = self.stack.last_mut() {
            rows.push(row);
        }
    }

    fn attach(&mut self, keyword: AffiliatedKeyword) {
        if let Some(Partial::Affiliated { keywords, .. }) = self.stack.last_mut() {
            keywords.push(keyword);
        }
    }
}

impl<'s> Sink<'s> for TreeBuilder {
    fn end(&mut self, _container: Container, span: Span) {
        let end = self.span(span).end;
        match self.stack.pop() {
            Some(Partial::Block(mut block)) => {
                block.span_mut().end = end;
                self.block(block);
            }
            Some(Partial::Item(mut item)) => {
                item.span.end = end;
                if let Some(Partial::Block(Block::List { items, .. })) = self.stack.last_mut() {
                    items.push(item);
                }
            }
            Some(Partial::Tag(inlines)) => {
                if let Some(Partial::Item(item)) = self.stack.last_mut() {
                    item.tag = Some(inlines);
                }
            }
            Some(Partial::Row(mut row)) => {
                if let TableRow::Cells { span, .. } = &mut row {
                    span.end = end;
                }
                self.row(row);
            }
            Some(Partial::Cell(mut cell)) => {
                cell.span.end = end;
                if let Some(Partial::Row(TableRow::Cells { cells, .. })) = self.stack.last_mut() {
                    cells.push(cell);
                }
            }
            Some(Partial::Caption(mut caption)) => {
                if let AffiliatedKeyword::Caption { span, .. } = &mut caption {
                    span.end = end;
                }
                self.attach(caption);
            }
            Some(Partial::Affiliated {
                keywords,
                block: Some(block),
                start,
            }) => self.block(Block::Affiliated {
                keywords,
                block,
                span: Span::new(start, end),
            }),
            Some(Partial::Inline(mut inline)) => {
                inline.span_mut().end = end;
                self.inline(inline);
            }
            Some(Partial::Affiliated { block: None, .. }) | None => {}
        }
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.log.diagnostic(diagnostic);
    }

    fn paragraph(&mut self, span: Span) {
        let span = self.span(span);
        self.open_block(Block::Paragraph {
            inlines: Vec::new(),
            span,
        });
    }

    fn heading(
        &mut self,
        level: usize,
        todo: Option<Text<'s>>,
        priority: Option<Text<'s>>,
        commented: bool,
        tags: Vec<Text<'s>>,
        span: Span,
    ) {
        let span = self.span(span);
        self.open_block(Block::Heading {
            level,
            todo: optional(todo),
            priority: optional(priority),
            commented,
            tags: tags.into_iter().map(string).collect(),
            inlines: Vec::new(),
            span,
        });
    }

    fn planning(&mut self, entries: Pairs<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::Planning {
            entries: pairs(entries),
            span,
        });
    }

    fn property_drawer(&mut self, properties: Pairs<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::PropertyDrawer {
            properties: pairs(properties),
            span,
        });
    }

    fn drawer(&mut self, name: Text<'s>, span: Span) {
        let span = self.span(span);
        self.open_block(Block::Drawer {
            name: string(name),
            children: Vec::new(),
            span,
        });
    }

    fn greater_block(&mut self, name: Text<'s>, parameters: Option<Text<'s>>, span: Span) {
        let span = self.span(span);
        self.open_block(Block::GreaterBlock {
            name: string(name),
            parameters: optional(parameters),
            children: Vec::new(),
            span,
        });
    }

    fn dynamic_block(&mut self, arguments: Text<'s>, span: Span) {
        let span = self.span(span);
        self.open_block(Block::DynamicBlock {
            arguments: string(arguments),
            children: Vec::new(),
            span,
        });
    }

    fn code_block(
        &mut self,
        language: Option<Text<'s>>,
        header_args: Option<Text<'s>>,
        content: Text<'s>,
        span: Span,
    ) {
        let span = self.span(span);
        self.block(Block::CodeBlock {
            language: optional(language),
            header_args: optional(header_args),
            content: string(content),
            span,
        });
    }

    fn example(&mut self, parameters: Option<Text<'s>>, content: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::Example {
            parameters: optional(parameters),
            content: string(content),
            span,
        });
    }

    fn raw_block(
        &mut self,
        format: Text<'s>,
        parameters: Option<Text<'s>>,
        content: Text<'s>,
        span: Span,
    ) {
        let span = self.span(span);
        self.block(Block::RawBlock {
            format: string(format),
            parameters: optional(parameters),
            content: string(content),
            span,
        });
    }

    fn comment_block(&mut self, parameters: Option<Text<'s>>, content: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::CommentBlock {
            parameters: optional(parameters),
            content: string(content),
            span,
        });
    }

    fn verse(&mut self, parameters: Option<Text<'s>>, span: Span) {
        let span = self.span(span);
        self.open_block(Block::Verse {
            parameters: optional(parameters),
            inlines: Vec::new(),
            span,
        });
    }

    fn fixed_width(&mut self, content: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::FixedWidth {
            content: string(content),
            span,
        });
    }

    fn comment(&mut self, content: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::Comment {
            content: string(content),
            span,
        });
    }

    fn latex_environment(&mut self, source: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::LatexEnvironment {
            source: string(source),
            span,
        });
    }

    fn horizontal_rule(&mut self, span: Span) {
        let span = self.span(span);
        self.block(Block::HorizontalRule { span });
    }

    fn keyword(&mut self, key: Text<'s>, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::Keyword {
            key: string(key),
            value: string(value),
            span,
        });
    }

    fn call_line(&mut self, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::CallLine {
            value: string(value),
            span,
        });
    }

    fn clock(&mut self, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::Clock {
            value: string(value),
            span,
        });
    }

    fn diary_sexp(&mut self, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::DiarySexp {
            value: string(value),
            span,
        });
    }

    fn table_el(&mut self, source: Text<'s>, span: Span) {
        let span = self.span(span);
        self.block(Block::TableEl {
            source: string(source),
            span,
        });
    }

    fn list(&mut self, kind: ListKind, indent: usize, span: Span) {
        let span = self.span(span);
        self.open_block(Block::List {
            kind,
            indent,
            items: Vec::new(),
            span,
        });
    }

    fn list_item(
        &mut self,
        bullet: Text<'s>,
        counter: Option<Text<'s>>,
        checkbox: Option<CheckboxState>,
        span: Span,
    ) {
        let span = self.span(span);
        self.stack.push(Partial::Item(ListItem {
            bullet: string(bullet),
            counter: optional(counter),
            checkbox,
            tag: None,
            children: Vec::new(),
            span,
        }));
    }

    fn item_tag(&mut self, _span: Span) {
        self.stack.push(Partial::Tag(Vec::new()));
    }

    fn table(&mut self, span: Span) {
        let span = self.span(span);
        self.open_block(Block::Table {
            rows: Vec::new(),
            formulas: Vec::new(),
            span,
        });
    }

    fn table_row(&mut self, span: Span) {
        let span = self.span(span);
        let cells = Vec::new();
        self.stack
            .push(Partial::Row(TableRow::Cells { cells, span }));
    }

    fn table_cell(&mut self, span: Span) {
        let span = self.span(span);
        let inlines = Vec::new();
        self.stack.push(Partial::Cell(TableCell { inlines, span }));
    }

    fn table_rule(&mut self, text: Option<Text<'s>>, span: Span) {
        let span = self.span(span);
        self.row(TableRow::Rule {
            text: optional(text),
            span,
        });
    }

    fn table_formula(&mut self, value: Text<'s>, _span: Span) {
        if let Some(Partial::Block(Block::Table { formulas, .. })) = self.stack.last_mut() {
            formulas.push(string(value));
        }
    }

    fn footnote_def(&mut self, label: Text<'s>, span: Span) {
        let span = self.span(span);
        self.open_block(Block::FootnoteDef {
            label: string(label),
            children: Vec::new(),
            span,
        });
    }

    fn affiliated(&mut self, span: Span) {
        let start = self.span(span).start;
        self.stack.push(Partial::Affiliated {
            keywords: Vec::new(),
            block: None,
            start,
        });
    }

    fn caption(&mut self, short: Option<Text<'s>>, span: Span) {
        let span = self.span(span);
        self.stack
            .push(Partial::Caption(AffiliatedKeyword::Caption {
                short: optional(short),
                inlines: Vec::new(),
                span,
            }));
    }

    fn affiliated_keyword(
        &mut self,
        key: Text<'s>,
        option: Option<Text<'s>>,
        value: Text<'s>,
        span: Span,
    ) {
        let span = self.span(span);
        self.attach(AffiliatedKeyword::Keyword {
            key: string(key),
            option: optional(option),
            value: string(value),
            span,
        });
    }

    fn text(&mut self, text: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Text {
            text: string(text),
            span,
        });
    }

    fn soft_break(&mut self, span: Span) {
        let span = self.span(span);
        self.inline(Inline::SoftBreak { span });
    }

    fn line_break(&mut self, span: Span) {
        let span = self.span(span);
        self.inline(Inline::LineBreak { span });
    }

    fn bold(&mut self, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Bold(Vec::new(), span));
    }

    fn italic(&mut self, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Italic(Vec::new(), span));
    }

    fn underline(&mut self, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Underline(Vec::new(), span));
    }

    fn strikethrough(&mut self, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Strikethrough(Vec::new(), span));
    }

    fn superscript(&mut self, braced: bool, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Superscript {
            children: Vec::new(),
            braced,
            span,
        });
    }

    fn subscript(&mut self, braced: bool, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Subscript {
            children: Vec::new(),
            braced,
            span,
        });
    }

    fn code(&mut self, content: Text<'s>, verbatim: bool, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Code {
            content: string(content),
            verbatim,
            span,
        });
    }

    fn link(&mut self, url: Text<'s>, form: LinkForm, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::Link {
            url: string(url),
            form,
            children: Vec::new(),
            span,
        });
    }

    fn footnote_ref(&mut self, label: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::FootnoteRef {
            label: string(label),
            span,
        });
    }

    fn footnote_definition(&mut self, label: Text<'s>, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::FootnoteDefinition {
            label: string(label),
            children: Vec::new(),
            span,
        });
    }

    fn math(&mut self, source: Text<'s>, delimiter: MathDelimiter, span: Span) {
        let span = self.span(span);
        self.inline(Inline::MathInline {
            source: string(source),
            delimiter,
            span,
        });
    }

    fn latex_macro(&mut self, source: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::LatexMacro {
            source: string(source),
            span,
        });
    }

    fn entity(&mut self, name: Text<'s>, braces: bool, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Entity {
            name: string(name),
            braces,
            span,
        });
    }

    fn timestamp(&mut self, active: bool, value: Text<'s>, end: Option<Text<'s>>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Timestamp {
            active,
            value: string(value),
            end: optional(end),
            span,
        });
    }

    fn export_snippet(&mut self, backend: Text<'s>, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::ExportSnippet {
            backend: string(backend),
            value: string(value),
            span,
        });
    }

    fn macro_call(&mut self, name: Text<'s>, arguments: Option<Text<'s>>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Macro {
            name: string(name),
            arguments: optional(arguments),
            span,
        });
    }

    fn statistics_cookie(&mut self, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::StatisticsCookie {
            value: string(value),
            span,
        });
    }

    fn target(&mut self, value: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Target {
            value: string(value),
            span,
        });
    }

    fn radio_target(&mut self, span: Span) {
        let span = self.span(span);
        self.open_inline(Inline::RadioTarget {
            children: Vec::new(),
            span,
        });
    }

    fn citation(&mut self, style: Option<Text<'s>>, body: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::Citation {
            style: optional(style),
            body: string(body),
            span,
        });
    }

    fn source_inline(
        &mut self,
        language: Text<'s>,
        header_args: Option<Text<'s>>,
        source: Text<'s>,
        span: Span,
    ) {
        let span = self.span(span);
        self.inline(Inline::SourceInline {
            language: string(language),
            header_args: optional(header_args),
            source: string(source),
            span,
        });
    }

    fn babel_call(&mut self, source: Text<'s>, span: Span) {
        let span = self.span(span);
        self.inline(Inline::BabelCall {
            source: string(source),
            span,
        });
    }
}

/// Parse a run of inline markup on its own.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_inlines(text: &str, objects: crate::inline::Objects) -> Vec<Inline> {
    let mut builder = TreeBuilder::default();
    builder.stack.push(Partial::Tag(Vec::new()));
    crate::inline::parse(
        text,
        0,
        crate::inline::Lines::Keep(0),
        objects,
        &mut builder,
    );
    match builder.stack.pop() {
        Some(Partial::Tag(inlines)) => inlines,
        _ => Vec::new(),
    }
}
