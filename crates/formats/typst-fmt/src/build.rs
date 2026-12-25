//! Builds a [`TypstDoc`] from the constructs reported to it.

use std::borrow::Cow;

use crate::ast::*;
use crate::sink::Sink;

/// A construct whose content is still being collected.
enum Partial {
    Document,
    Block(BlockKind),
    Inline(InlineKind),
    Item(ListItem),
    Term,
    Desc,
    Row(TableRow),
    Cell(TableCell),
    Caption,
}

struct Open {
    partial: Partial,
    /// Whether children are inline content.
    inline: bool,
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
}

#[derive(Default)]
pub(crate) struct TreeBuilder {
    open: Vec<Open>,
    doc: TypstDoc,
}

type Str<'a> = Cow<'a, str>;

fn string(s: Option<Str<'_>>) -> Option<String> {
    s.map(Cow::into_owned)
}

impl TreeBuilder {
    pub(crate) fn finish(mut self) -> TypstDoc {
        while !self.open.is_empty() {
            self.end(Span::NONE);
        }
        self.doc
    }

    fn in_inline(&self) -> bool {
        self.open.last().is_some_and(|o| o.inline)
    }

    fn add_block(&mut self, kind: BlockKind, span: Span) {
        let block = Block { kind, span };
        match self.open.last_mut() {
            Some(o) if o.inline => o.inlines.push(Inline {
                kind: InlineKind::Block(Box::new(block)),
                span,
            }),
            Some(o) => o.blocks.push(block),
            None => self.doc.blocks.push(block),
        }
    }

    fn add_inline(&mut self, kind: InlineKind, span: Span) {
        let inline = Inline { kind, span };
        match self.open.last_mut() {
            Some(o) if o.inline => o.inlines.push(inline),
            _ => self.add_block(BlockKind::Paragraph(vec![inline]), span),
        }
    }

    fn start(&mut self, partial: Partial, inline: bool) {
        self.open.push(Open {
            partial,
            inline,
            blocks: Vec::new(),
            inlines: Vec::new(),
        });
    }

    fn start_inline(&mut self, kind: InlineKind) {
        self.start(Partial::Inline(kind), true);
    }

    fn parent(&mut self) -> Option<&mut BlockKind> {
        match &mut self.open.last_mut()?.partial {
            Partial::Block(kind) => Some(kind),
            _ => None,
        }
    }

    fn definition(&mut self) -> Option<&mut DefinitionItem> {
        match self.parent()? {
            BlockKind::DefinitionList { items, .. } => items.last_mut(),
            _ => None,
        }
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn end(&mut self, span: Span) {
        let Some(Open {
            partial,
            blocks,
            inlines,
            ..
        }) = self.open.pop()
        else {
            return;
        };
        match partial {
            Partial::Document => {
                self.doc.blocks.extend(blocks);
                self.doc.span = span;
            }
            Partial::Block(mut kind) => {
                match &mut kind {
                    BlockKind::Paragraph(body) | BlockKind::Heading { body, .. } => *body = inlines,
                    BlockKind::Quote { body, .. }
                    | BlockKind::Call { body, .. }
                    | BlockKind::Figure(Figure { body, .. }) => *body = blocks,
                    // Their parts were added as they ended.
                    _ => {}
                }
                self.add_block(kind, span);
            }
            Partial::Inline(mut kind) => {
                if let Some(body) = inline_children(&mut kind) {
                    *body = inlines;
                }
                self.add_inline(kind, span);
            }
            Partial::Item(item) => {
                if let Some(BlockKind::List { items, .. }) = self.parent() {
                    items.push(ListItem {
                        blocks,
                        span,
                        ..item
                    });
                }
            }
            Partial::Term => {
                if let Some(BlockKind::DefinitionList { items, .. }) = self.parent() {
                    items.push(DefinitionItem {
                        term: inlines,
                        span,
                        ..Default::default()
                    });
                }
            }
            Partial::Desc => {
                if let Some(item) = self.definition() {
                    item.desc = inlines;
                    item.span.end = span.end;
                }
            }
            Partial::Row(row) => {
                if let Some(BlockKind::Table(table)) = self.parent() {
                    table.rows.push(TableRow { span, ..row });
                }
            }
            Partial::Cell(cell) => {
                if let Some(Partial::Row(row)) = self.open.last_mut().map(|o| &mut o.partial) {
                    row.cells.push(TableCell {
                        content: inlines,
                        span,
                        ..cell
                    });
                }
            }
            Partial::Caption => {
                if let Some(BlockKind::Figure(figure)) = self.parent() {
                    figure.caption = Some(inlines);
                }
            }
        }
    }

    fn start_document(&mut self, _: Span) {
        self.start(Partial::Document, false);
    }

    fn start_paragraph(&mut self, _: Span) {
        self.start(Partial::Block(BlockKind::Paragraph(Vec::new())), true);
    }

    fn start_heading(&mut self, level: usize, _: Span) {
        let body = Vec::new();
        self.start(Partial::Block(BlockKind::Heading { level, body }), true);
    }

    fn start_list(&mut self, ordered: bool, tight: bool, _: Span) {
        let list = BlockKind::List {
            ordered,
            tight,
            items: Vec::new(),
        };
        self.start(Partial::Block(list), false);
    }

    fn start_list_item(&mut self, number: Option<u64>, _: Span) {
        let item = ListItem {
            number,
            ..Default::default()
        };
        self.start(Partial::Item(item), false);
    }

    fn start_definition_list(&mut self, tight: bool, _: Span) {
        let items = Vec::new();
        self.start(
            Partial::Block(BlockKind::DefinitionList { tight, items }),
            false,
        );
    }

    fn start_term(&mut self, _: Span) {
        self.start(Partial::Term, true);
    }

    fn start_desc(&mut self, _: Span) {
        self.start(Partial::Desc, true);
    }

    fn start_quote(&mut self, args: Option<Str<'a>>, _: Span) {
        let quote = BlockKind::Quote {
            args: string(args),
            body: Vec::new(),
        };
        self.start(Partial::Block(quote), false);
    }

    fn start_table(
        &mut self,
        columns: usize,
        tracks: Option<Str<'a>>,
        args: Option<Str<'a>>,
        _: Span,
    ) {
        let table = Table {
            columns,
            tracks: string(tracks),
            args: string(args),
            rows: Vec::new(),
        };
        self.start(Partial::Block(BlockKind::Table(table)), false);
    }

    fn start_table_row(&mut self, kind: RowKind, _: Span) {
        let row = TableRow {
            kind,
            ..Default::default()
        };
        self.start(Partial::Row(row), false);
    }

    fn start_table_cell(&mut self, colspan: usize, rowspan: usize, args: Option<Str<'a>>, _: Span) {
        let cell = TableCell {
            colspan,
            rowspan,
            args: string(args),
            ..Default::default()
        };
        self.start(Partial::Cell(cell), true);
    }

    fn start_figure(&mut self, content: bool, args: Option<Str<'a>>, _: Span) {
        let figure = Figure {
            content,
            args: string(args),
            ..Default::default()
        };
        self.start(Partial::Block(BlockKind::Figure(figure)), false);
    }

    fn start_caption(&mut self, _: Span) {
        self.start(Partial::Caption, true);
    }

    fn start_call(&mut self, name: Str<'a>, args: Option<Str<'a>>, _: Span) {
        let (name, args) = (name.into_owned(), string(args));
        if self.in_inline() {
            let body = Vec::new();
            self.start_inline(InlineKind::Call { name, args, body });
        } else {
            let body = Vec::new();
            self.start(Partial::Block(BlockKind::Call { name, args, body }), false);
        }
    }

    fn start_strong(&mut self, call: bool, _: Span) {
        let body = Vec::new();
        self.start_inline(InlineKind::Strong { call, body });
    }

    fn start_emph(&mut self, call: bool, _: Span) {
        let body = Vec::new();
        self.start_inline(InlineKind::Emph { call, body });
    }

    fn start_underline(&mut self, _: Span) {
        self.start_inline(InlineKind::Underline(Vec::new()));
    }

    fn start_strike(&mut self, _: Span) {
        self.start_inline(InlineKind::Strike(Vec::new()));
    }

    fn start_subscript(&mut self, _: Span) {
        self.start_inline(InlineKind::Subscript(Vec::new()));
    }

    fn start_superscript(&mut self, _: Span) {
        self.start_inline(InlineKind::Superscript(Vec::new()));
    }

    fn start_small_caps(&mut self, _: Span) {
        self.start_inline(InlineKind::SmallCaps(Vec::new()));
    }

    fn start_footnote(&mut self, _: Span) {
        self.start_inline(InlineKind::Footnote(Vec::new()));
    }

    fn start_link(&mut self, url: Str<'a>, form: LinkForm, _: Span) {
        self.start_inline(InlineKind::Link {
            url: url.into_owned(),
            form,
            body: Vec::new(),
        });
    }

    fn start_ref(&mut self, target: Str<'a>, supplement: bool, _: Span) {
        self.start_inline(InlineKind::Ref {
            target: target.into_owned(),
            supplement: supplement.then(Vec::new),
        });
    }

    fn code_block(&mut self, lang: Option<Str<'a>>, content: Str<'a>, fence: usize, span: Span) {
        let block = BlockKind::CodeBlock {
            lang: string(lang),
            content: content.into_owned(),
            fence,
        };
        self.add_block(block, span);
    }

    fn list_comment(&mut self, text: Str<'a>, span: Span) {
        let text = text.into_owned();
        let comments = match self.parent() {
            Some(BlockKind::List { items, .. }) => {
                items.last_mut().map(|i| &mut i.trailing_comments)
            }
            _ => self.definition().map(|i| &mut i.trailing_comments),
        };
        if let Some(comments) = comments {
            comments.push(Comment { text, span });
        }
    }

    fn horizontal_rule(&mut self, span: Span) {
        self.add_block(BlockKind::HorizontalRule, span);
    }

    fn image(&mut self, url: Str<'a>, alt: Option<Str<'a>>, args: Option<Str<'a>>, span: Span) {
        let image = Image {
            url: url.into_owned(),
            alt: string(alt),
            args: string(args),
        };
        if self.in_inline() {
            self.add_inline(InlineKind::Image(image), span);
        } else {
            self.add_block(BlockKind::Image(image), span);
        }
    }

    fn label(&mut self, name: Str<'a>, span: Span) {
        if self.in_inline() {
            self.add_inline(InlineKind::Label(name.into_owned()), span);
        } else {
            self.add_block(BlockKind::Label(name.into_owned()), span);
        }
    }

    fn comment(&mut self, text: Str<'a>, span: Span) {
        if self.in_inline() {
            self.add_inline(InlineKind::Comment(text.into_owned()), span);
        } else {
            self.add_block(BlockKind::Comment(text.into_owned()), span);
        }
    }

    fn raw(&mut self, source: Str<'a>, span: Span) {
        if self.in_inline() {
            self.add_inline(InlineKind::Raw(source.into_owned()), span);
        } else {
            self.add_block(BlockKind::Raw(source.into_owned()), span);
        }
    }

    fn text(&mut self, text: Str<'a>, span: Span) {
        self.add_inline(InlineKind::Text(text.into_owned()), span);
    }

    fn code(&mut self, lang: Option<Str<'a>>, content: Str<'a>, fence: usize, span: Span) {
        let code = InlineKind::Code {
            lang: string(lang),
            content: content.into_owned(),
            fence,
        };
        self.add_inline(code, span);
    }

    fn line_break(&mut self, span: Span) {
        self.add_inline(InlineKind::LineBreak, span);
    }

    fn soft_break(&mut self, span: Span) {
        self.add_inline(InlineKind::SoftBreak, span);
    }

    fn parbreak(&mut self, span: Span) {
        self.add_inline(InlineKind::Parbreak, span);
    }

    fn math_inline(&mut self, source: Str<'a>, span: Span) {
        self.add_inline(InlineKind::MathInline(source.into_owned()), span);
    }

    fn math_display(&mut self, source: Str<'a>, span: Span) {
        self.add_inline(InlineKind::MathDisplay(source.into_owned()), span);
    }

    fn smart_quote(&mut self, double: bool, span: Span) {
        self.add_inline(InlineKind::SmartQuote { double }, span);
    }

    fn shorthand(&mut self, source: Str<'a>, span: Span) {
        self.add_inline(InlineKind::Shorthand(source.into_owned()), span);
    }
}
