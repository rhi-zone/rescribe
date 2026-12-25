//! Parsing into the AST.

use crate::ast::*;
use std::borrow::Cow;

use crate::lexer::Src;
use crate::machine::{End, Image, Machine, MacroCall, Mode, Sink, Step, Style};

/// Parse XWiki source, given as text or bytes, into an [`XwikiDoc`].
///
/// Never fails. Invalid UTF-8 is replaced by U+FFFD; spans still refer to the
/// original bytes.
pub fn parse<T: AsRef<[u8]> + ?Sized>(input: &T) -> (XwikiDoc, Vec<Diagnostic>) {
    let input = input.as_ref();
    let mut machine = Machine::new(Mode::Document);
    let mut builder = TreeBuilder::default();
    while let Step::Continue = machine.step(Src::complete(input), &mut builder) {}
    (builder.finish(input.len()), machine.diagnostics)
}

/// Builds the tree directly from the constructs the parser recognizes.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    root: Vec<Block>,
    open: Vec<Node>,
}

/// An open construct. Only the lists its kind of construct has are used.
struct Node {
    kind: Kind,
    params: Params,
    start: usize,
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
    items: Vec<ListItem>,
    definitions: Vec<DefinitionItem>,
    rows: Vec<TableRow>,
    cells: Vec<TableCell>,
}

enum Kind {
    Paragraph,
    Heading { level: u8 },
    Blockquote,
    List { ordered: bool },
    ListItem,
    DefinitionList,
    DefinitionItem { is_term: bool },
    Table,
    TableRow,
    TableCell { is_header: bool, bang: bool },
    Group,
    Styled(fn(Vec<Inline>, Span) -> Inline),
    Format,
    Link { url: String, freestanding: bool },
    CaptionedImage { url: String, alt: Option<String> },
}

impl TreeBuilder {
    fn start(&mut self, kind: Kind, params: Params, span: Span) {
        self.open.push(Node {
            kind,
            params,
            start: span.start,
            blocks: Vec::new(),
            inlines: Vec::new(),
            items: Vec::new(),
            definitions: Vec::new(),
            rows: Vec::new(),
            cells: Vec::new(),
        });
    }

    fn block(&mut self, block: Block) {
        match self.open.last_mut() {
            Some(node) => node.blocks.push(block),
            None => self.root.push(block),
        }
    }

    fn inline(&mut self, inline: Inline) {
        match self.open.last_mut() {
            Some(node) => node.inlines.push(inline),
            None => self.root.push(Block::Paragraph {
                inlines: vec![inline],
                params: Params::new(),
                span: Span::NONE,
            }),
        }
    }

    pub fn close(&mut self, end: usize) {
        let Some(node) = self.open.pop() else {
            return;
        };
        let params = node.params;
        let span = Span::new(node.start, end);
        match node.kind {
            Kind::Paragraph => self.block(Block::Paragraph {
                inlines: node.inlines,
                params,
                span,
            }),
            Kind::Heading { level } => self.block(Block::Heading {
                level,
                inlines: node.inlines,
                params,
                span,
            }),
            Kind::Blockquote => self.block(Block::Blockquote {
                children: node.blocks,
                params,
                span,
            }),
            Kind::List { ordered } => self.block(Block::List {
                ordered,
                items: node.items,
                params,
                span,
            }),
            Kind::ListItem => {
                if let Some(list) = self.open.last_mut() {
                    list.items.push(ListItem {
                        blocks: node.blocks,
                        params,
                        span,
                    });
                }
            }
            Kind::DefinitionList => self.block(Block::DefinitionList {
                items: node.definitions,
                params,
                span,
            }),
            Kind::DefinitionItem { is_term } => {
                if let Some(list) = self.open.last_mut() {
                    list.definitions.push(DefinitionItem {
                        is_term,
                        blocks: node.blocks,
                        params,
                        span,
                    });
                }
            }
            Kind::Table => self.block(Block::Table {
                rows: node.rows,
                params,
                span,
            }),
            Kind::TableRow => {
                if let Some(table) = self.open.last_mut() {
                    table.rows.push(TableRow {
                        cells: node.cells,
                        params,
                        span,
                    });
                }
            }
            Kind::TableCell { is_header, bang } => {
                if let Some(row) = self.open.last_mut() {
                    row.cells.push(TableCell {
                        is_header,
                        bang,
                        inlines: node.inlines,
                        params,
                        span,
                    });
                }
            }
            Kind::Group => {
                let blocks = node.blocks;
                let in_line = self.open.last().is_some_and(|parent| {
                    matches!(parent.kind, Kind::Heading { .. } | Kind::TableCell { .. })
                });
                if in_line {
                    self.inline(Inline::Group {
                        blocks,
                        params,
                        span,
                    });
                } else {
                    self.block(Block::Group {
                        blocks,
                        params,
                        span,
                    });
                }
            }
            Kind::Styled(make) => self.inline(make(node.inlines, span)),
            Kind::Format => self.inline(Inline::Format {
                params,
                children: node.inlines,
                span,
            }),
            Kind::Link { url, freestanding } => self.inline(Inline::Link {
                url,
                label: node.inlines,
                params,
                freestanding,
                span,
            }),
            Kind::CaptionedImage { url, alt } => self.inline(Inline::CaptionedImage {
                url,
                alt,
                params,
                caption: node.blocks,
                span,
            }),
        }
    }

    pub fn finish(mut self, len: usize) -> XwikiDoc {
        while !self.open.is_empty() {
            self.close(len);
        }
        XwikiDoc {
            blocks: self.root,
            span: Span::new(0, len),
        }
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start_paragraph(&mut self, params: Params, span: Span) {
        self.start(Kind::Paragraph, params, span);
    }

    fn start_heading(&mut self, level: u8, params: Params, span: Span) {
        self.start(Kind::Heading { level }, params, span);
    }

    fn start_blockquote(&mut self, params: Params, span: Span) {
        self.start(Kind::Blockquote, params, span);
    }

    fn start_list(&mut self, ordered: bool, params: Params, span: Span) {
        self.start(Kind::List { ordered }, params, span);
    }

    fn start_list_item(&mut self, params: Params, span: Span) {
        self.start(Kind::ListItem, params, span);
    }

    fn start_definition_list(&mut self, params: Params, span: Span) {
        self.start(Kind::DefinitionList, params, span);
    }

    fn start_definition_item(&mut self, is_term: bool, params: Params, span: Span) {
        self.start(Kind::DefinitionItem { is_term }, params, span);
    }

    fn start_table(&mut self, params: Params, span: Span) {
        self.start(Kind::Table, params, span);
    }

    fn start_table_row(&mut self, params: Params, span: Span) {
        self.start(Kind::TableRow, params, span);
    }

    fn start_table_cell(&mut self, is_header: bool, bang: bool, params: Params, span: Span) {
        self.start(Kind::TableCell { is_header, bang }, params, span);
    }

    fn start_group(&mut self, params: Params, span: Span) {
        self.start(Kind::Group, params, span);
    }

    fn start_style(&mut self, style: Style, span: Span) {
        let make = match style {
            Style::Bold => Inline::Bold,
            Style::Italic => Inline::Italic,
            Style::Underline => Inline::Underline,
            Style::Strikeout => Inline::Strikeout,
            Style::Superscript => Inline::Superscript,
            Style::Subscript => Inline::Subscript,
            Style::Monospace => Inline::Monospace,
        };
        self.start(Kind::Styled(make), Params::new(), span);
    }

    fn start_format(&mut self, params: Params, span: Span) {
        self.start(Kind::Format, params, span);
    }

    fn start_link(&mut self, url: Cow<'a, str>, params: Params, freestanding: bool, span: Span) {
        let url = url.into_owned();
        self.start(Kind::Link { url, freestanding }, params, span);
    }

    fn start_captioned_image(&mut self, image: Image<'a>, span: Span) {
        let kind = Kind::CaptionedImage {
            url: image.url.into_owned(),
            alt: image.alt,
        };
        self.start(kind, image.params, span);
    }

    fn end(&mut self, _what: End, at: usize) {
        self.close(at);
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        params: Params,
        content: Cow<'a, str>,
        closed: bool,
        span: Span,
    ) {
        self.block(Block::CodeBlock {
            content: content.into_owned(),
            language,
            params,
            closed,
            span,
        });
    }

    fn verbatim_block(&mut self, params: Params, content: Cow<'a, str>, closed: bool, span: Span) {
        self.block(Block::VerbatimBlock {
            content: content.into_owned(),
            params,
            closed,
            span,
        });
    }

    fn horizontal_rule(&mut self, params: Params, span: Span) {
        self.block(Block::HorizontalRule { params, span });
    }

    fn macro_block(&mut self, call: MacroCall<'a>, span: Span) {
        self.block(Block::MacroBlock {
            name: call.name.into_owned(),
            params: call.params.into_owned(),
            content: call.content.map(Into::into),
            closed: call.closed,
            span,
        });
    }

    fn empty_lines(&mut self, count: usize, span: Span) {
        self.block(Block::EmptyLines { count, span });
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }

    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak { span });
    }

    fn line_break(&mut self, span: Span) {
        self.inline(Inline::LineBreak { span });
    }

    fn verbatim(&mut self, content: Cow<'a, str>, closed: bool, span: Span) {
        self.inline(Inline::Verbatim {
            content: content.into_owned(),
            closed,
            span,
        });
    }

    fn macro_inline(&mut self, call: MacroCall<'a>, span: Span) {
        self.inline(Inline::Macro {
            name: call.name.into_owned(),
            params: call.params.into_owned(),
            content: call.content.map(Into::into),
            closed: call.closed,
            span,
        });
    }

    fn image(&mut self, image: Image<'a>, freestanding: bool, span: Span) {
        self.inline(Inline::Image {
            url: image.url.into_owned(),
            alt: image.alt,
            params: image.params,
            freestanding,
            span,
        });
    }
}
