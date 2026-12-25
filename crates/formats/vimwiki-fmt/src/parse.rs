//! Tree reader.

use std::borrow::Cow;

use crate::ast::*;
use crate::block::Reader;
use crate::sink::{Construct, Sink, Style};

/// Parse a VimWiki string into a [`VimwikiDoc`].
pub fn parse(input: &str) -> (VimwikiDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Invalid UTF-8 is replaced with U+FFFD, with a diagnostic.
pub(crate) fn parse_bytes(input: &[u8]) -> (VimwikiDoc, Vec<Diagnostic>) {
    let mut reader = Reader::default();
    let mut builder = TreeBuilder::default();
    let mut rest = input;
    while let Some(consumed) = reader.step(rest, true, &mut builder) {
        rest = &rest[consumed..];
    }
    reader.finish(&mut builder);
    (builder.into_doc(input.len()), reader.take_diagnostics())
}

/// A node whose end has not been reached.
enum Open {
    Block(Block),
    Item(ListItem),
    Row(Vec<TableCell>, Span),
    Cell(TableCell),
    Term(Vec<Inline>, Span),
    Definition(Definition),
    Inline(Inline),
    Comment {
        style: CommentStyle,
        /// `None` before the first line.
        text: Option<String>,
        span: Span,
    },
}

/// What a comment or placeholder becomes, depending on where it stands.
enum Place {
    Block,
    Row,
    Inline,
}

/// Builds the AST directly from what the parser recognizes.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    blocks: Vec<Block>,
    open: Vec<Open>,
}

impl TreeBuilder {
    pub(crate) fn into_doc(self, len: usize) -> VimwikiDoc {
        debug_assert!(self.open.is_empty());
        VimwikiDoc {
            blocks: self.blocks,
            span: Span::new(0, len),
        }
    }

    fn push_block(&mut self, block: Block) {
        match self.open.last_mut() {
            Some(Open::Block(Block::Blockquote { blocks, .. })) => blocks.push(block),
            Some(Open::Item(item)) => item.blocks.push(block),
            _ => self.blocks.push(block),
        }
    }

    fn place(&self) -> Place {
        match self.open.last() {
            None | Some(Open::Item(_) | Open::Block(Block::Blockquote { .. })) => Place::Block,
            Some(Open::Block(Block::Table { .. })) => Place::Row,
            _ => Place::Inline,
        }
    }

    fn push_inline(&mut self, inline: Inline) {
        let inlines = match self.open.last_mut() {
            Some(Open::Block(
                Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. },
            )) => inlines,
            Some(Open::Cell(cell)) => &mut cell.inlines,
            Some(Open::Term(inlines, _)) => inlines,
            Some(Open::Definition(definition)) => &mut definition.inlines,
            Some(Open::Inline(
                Inline::Bold(inlines, _)
                | Inline::Italic(inlines, _)
                | Inline::Strikethrough(inlines, _)
                | Inline::Superscript(inlines, _)
                | Inline::Subscript(inlines, _),
            )) => inlines,
            Some(Open::Inline(Inline::Link { description, .. })) => {
                description.get_or_insert_default()
            }
            _ => return,
        };
        inlines.push(inline);
    }

    fn open(&mut self, block: Block) {
        self.open.push(Open::Block(block));
    }

    fn push_row(&mut self, row: TableRow) {
        if let Some(Open::Block(Block::Table { rows, .. })) = self.open.last_mut() {
            rows.push(row);
        }
    }

    /// Append a line to the open code or math block.
    fn push_line(&mut self, line: &str) {
        if let Some(Open::Block(
            Block::CodeBlock { content, .. } | Block::MathBlock { content, .. },
        )) = self.open.last_mut()
        {
            content.push_str(line);
            content.push('\n');
        }
    }

    fn close(&mut self, end: usize) {
        match self.open.pop() {
            Some(Open::Block(mut block)) => {
                let (Block::Paragraph { span, .. }
                | Block::Heading { span, .. }
                | Block::CodeBlock { span, .. }
                | Block::MathBlock { span, .. }
                | Block::Blockquote { span, .. }
                | Block::List { span, .. }
                | Block::Table { span, .. }
                | Block::HorizontalRule { span }
                | Block::DefinitionList { span, .. }
                | Block::Placeholder { span, .. }
                | Block::PlainHtml { span, .. }
                | Block::Comment { span, .. }) = &mut block;
                span.end = end;
                self.push_block(block);
            }
            Some(Open::Item(mut item)) => {
                item.span.end = end;
                if let Some(Open::Block(Block::List { items, .. })) = self.open.last_mut() {
                    items.push(item);
                }
            }
            Some(Open::Row(cells, span)) => self.push_row(TableRow::Cells {
                cells,
                span: Span::new(span.start, end),
            }),
            Some(Open::Cell(mut cell)) => {
                cell.span.end = end;
                if let Some(Open::Row(cells, _)) = self.open.last_mut() {
                    cells.push(cell);
                }
            }
            Some(Open::Term(term, span)) => {
                if let Some(Open::Block(Block::DefinitionList { items, .. })) = self.open.last_mut()
                {
                    items.push(DefinitionItem {
                        term,
                        definitions: Vec::new(),
                        span: Span::new(span.start, end),
                    });
                }
            }
            Some(Open::Definition(mut definition)) => {
                definition.span.end = end;
                if let Some(Open::Block(Block::DefinitionList { items, .. })) = self.open.last_mut()
                {
                    if items.is_empty() {
                        items.push(DefinitionItem {
                            term: Vec::new(),
                            definitions: Vec::new(),
                            span: definition.span,
                        });
                    }
                    if let Some(item) = items.last_mut() {
                        item.span.end = end;
                        item.definitions.push(definition);
                    }
                }
            }
            Some(Open::Inline(mut inline)) => {
                if let Inline::Bold(_, span)
                | Inline::Italic(_, span)
                | Inline::Strikethrough(_, span)
                | Inline::Superscript(_, span)
                | Inline::Subscript(_, span)
                | Inline::Link { span, .. } = &mut inline
                {
                    span.end = end;
                }
                self.push_inline(inline);
            }
            Some(Open::Comment { style, text, span }) => {
                let text = text.unwrap_or_default();
                let span = Span::new(span.start, end);
                match self.place() {
                    Place::Block => self.push_block(Block::Comment { style, text, span }),
                    Place::Row => self.push_row(TableRow::Comment { style, text, span }),
                    Place::Inline => self.push_inline(Inline::Comment { style, text, span }),
                }
            }
            None => {}
        }
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start_paragraph(&mut self, span: Span) {
        self.open(Block::Paragraph {
            inlines: Vec::new(),
            span,
        });
    }

    fn start_heading(&mut self, level: usize, centered: bool, span: Span) {
        self.open(Block::Heading {
            level,
            centered,
            inlines: Vec::new(),
            span,
        });
    }

    fn start_blockquote(&mut self, style: QuoteStyle, span: Span) {
        self.open(Block::Blockquote {
            style,
            blocks: Vec::new(),
            span,
        });
    }

    fn start_list(&mut self, ordered: bool, indent: usize, span: Span) {
        self.open(Block::List {
            ordered,
            indent,
            items: Vec::new(),
            span,
        });
    }

    fn start_list_item(&mut self, marker: Cow<'a, str>, checkbox: Option<char>, span: Span) {
        self.open.push(Open::Item(ListItem {
            marker: marker.into_owned(),
            checkbox,
            blocks: Vec::new(),
            span,
        }));
    }

    fn start_code_block(&mut self, attributes: Option<Cow<'a, str>>, span: Span) {
        self.open(Block::CodeBlock {
            attributes: attributes.map(Into::into),
            content: String::new(),
            span,
        });
    }

    fn code_line(&mut self, line: Cow<'a, str>, _span: Span) {
        self.push_line(&line);
    }

    fn start_math_block(&mut self, environment: Option<Cow<'a, str>>, span: Span) {
        self.open(Block::MathBlock {
            environment: environment.map(Into::into),
            content: String::new(),
            span,
        });
    }

    fn math_line(&mut self, line: Cow<'a, str>, _span: Span) {
        self.push_line(&line);
    }

    fn horizontal_rule(&mut self, span: Span) {
        self.push_block(Block::HorizontalRule { span });
    }

    fn start_table(&mut self, centered: bool, span: Span) {
        self.open(Block::Table {
            centered,
            rows: Vec::new(),
            span,
        });
    }

    fn table_separator(&mut self, columns: Vec<ColumnAlign>, span: Span) {
        self.push_row(TableRow::Separator { columns, span });
    }

    fn start_table_row(&mut self, span: Span) {
        self.open.push(Open::Row(Vec::new(), span));
    }

    fn start_table_cell(&mut self, kind: CellKind, span: Span) {
        self.open.push(Open::Cell(TableCell {
            kind,
            inlines: Vec::new(),
            span,
        }));
    }

    fn start_definition_list(&mut self, span: Span) {
        self.open(Block::DefinitionList {
            items: Vec::new(),
            span,
        });
    }

    fn start_definition_term(&mut self, span: Span) {
        self.open.push(Open::Term(Vec::new(), span));
    }

    fn start_definition_desc(&mut self, on_term_line: bool, span: Span) {
        self.open.push(Open::Definition(Definition {
            on_term_line,
            inlines: Vec::new(),
            span,
        }));
    }

    fn placeholder(&mut self, kind: PlaceholderKind, value: Option<Cow<'a, str>>, span: Span) {
        let value = value.map(Cow::into_owned);
        match self.place() {
            Place::Block => self.push_block(Block::Placeholder { kind, value, span }),
            Place::Row => self.push_row(TableRow::Placeholder { kind, value, span }),
            Place::Inline => self.push_inline(Inline::Placeholder { kind, value, span }),
        }
    }

    fn plain_html(&mut self, html: Cow<'a, str>, span: Span) {
        self.push_block(Block::PlainHtml {
            html: html.into_owned(),
            span,
        });
    }

    fn start_comment(&mut self, style: CommentStyle, span: Span) {
        self.open.push(Open::Comment {
            style,
            text: None,
            span,
        });
    }

    fn comment_line(&mut self, line: Cow<'a, str>, _span: Span) {
        if let Some(Open::Comment { text, .. }) = self.open.last_mut() {
            match text {
                Some(text) => {
                    text.push('\n');
                    text.push_str(&line);
                }
                None => *text = Some(line.into_owned()),
            }
        }
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Text(text.into_owned(), span));
    }

    fn soft_break(&mut self, span: Span) {
        self.push_inline(Inline::SoftBreak(span));
    }

    fn start_style(&mut self, style: Style, span: Span) {
        let styled = match style {
            Style::Bold => Inline::Bold,
            Style::Italic => Inline::Italic,
            Style::Strikethrough => Inline::Strikethrough,
            Style::Superscript => Inline::Superscript,
            Style::Subscript => Inline::Subscript,
        };
        self.open.push(Open::Inline(styled(Vec::new(), span)));
    }

    fn code(&mut self, code: Cow<'a, str>, delimiter: CodeDelimiter, span: Span) {
        self.push_inline(Inline::Code(code.into_owned(), delimiter, span));
    }

    fn math(&mut self, math: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Math(math.into_owned(), span));
    }

    fn start_link(&mut self, url: Cow<'a, str>, described: bool, span: Span) {
        self.open.push(Open::Inline(Inline::Link {
            url: url.into_owned(),
            description: described.then(Vec::new),
            span,
        }));
    }

    fn image(
        &mut self,
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        style: Option<Cow<'a, str>>,
        span: Span,
    ) {
        self.push_inline(Inline::Image {
            url: url.into_owned(),
            alt: alt.map(Into::into),
            style: style.map(Into::into),
            span,
        });
    }

    fn url(&mut self, url: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Url(url.into_owned(), span));
    }

    fn tags(&mut self, tags: Cow<'a, str>, span: Span) {
        let tags = tags.split(':').map(str::to_string).collect();
        self.push_inline(Inline::Tags(tags, span));
    }

    fn html(&mut self, tag: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Html(tag.into_owned(), span));
    }

    fn keyword(&mut self, word: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Keyword(word.into_owned(), span));
    }

    fn end(&mut self, _construct: Construct, span: Span) {
        self.close(span.end);
    }
}
