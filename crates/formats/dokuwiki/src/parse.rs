//! AST construction.

use crate::ast::*;
use crate::machine::{CellProps, CodeParts, Container, ImageParts, LabelParts, Sink, run};
use crate::scan::Mode;
use std::borrow::Cow;

/// Parse DokuWiki text into an AST. Never fails: what isn't valid markup is kept as text.
pub fn parse(input: &str) -> (DokuwikiDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Like [`parse`], for input that may not be UTF-8. Invalid sequences become U+FFFD; spans still
/// refer to the original bytes.
pub(crate) fn parse_bytes(input: &[u8]) -> (DokuwikiDoc, Vec<Diagnostic>) {
    let mut builder = Builder::default();
    if let Err(error) = std::str::from_utf8(input) {
        let start = error.valid_up_to();
        let end = error.error_len().map_or(input.len(), |len| start + len);
        builder.diagnostics.push(
            Diagnostic::new(
                Severity::Warning,
                "input is not valid UTF-8; invalid bytes replaced",
            )
            .with_code("dokuwiki::invalid-utf8")
            .with_span(Span::new(start, end)),
        );
    }
    run(input, &mut builder);
    let doc = DokuwikiDoc {
        blocks: builder.blocks,
    };
    (doc, builder.diagnostics)
}

/// Builds nodes directly as the machine closes them.
#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    open: Vec<Open>,
    cell: Option<CellProps>,
    row: (bool, Option<Separator>),
    diagnostics: Vec<Diagnostic>,
}

/// A container whose end hasn't been reached.
struct Open {
    start: usize,
    children: Children,
}

enum Children {
    Blocks(Vec<Block>),
    Inlines(Vec<Inline>),
    Items(Vec<ListItem>),
    /// A list item's content and its nested lists.
    Item(Vec<Inline>, Vec<Block>),
    Rows(Vec<TableRow>),
    Cells(Vec<TableCell>),
}

impl Builder {
    fn push_block(&mut self, block: Block) {
        match self.open.last_mut().map(|open| &mut open.children) {
            None => self.blocks.push(block),
            Some(Children::Blocks(blocks)) => blocks.push(block),
            Some(Children::Item(_, blocks)) if matches!(block, Block::List { .. }) => {
                blocks.push(block);
            }
            Some(Children::Inlines(inlines) | Children::Item(inlines, _)) => {
                inlines.push(Inline::Embedded(Box::new(block)));
            }
            Some(Children::Items(_) | Children::Rows(_) | Children::Cells(_)) => {
                unreachable!("the machine puts blocks only in blocks, items and inline content")
            }
        }
    }

    fn push_inline(&mut self, inline: Inline) {
        if let Some(Children::Inlines(inlines) | Children::Item(inlines, _)) =
            self.open.last_mut().map(|open| &mut open.children)
        {
            inlines.push(inline);
        }
    }
}

fn image(parts: ImageParts<'_>, span: Span) -> Image {
    Image {
        url: parts.url.into_owned(),
        params: parts.params.map(Into::into),
        alt: parts.alt.map(Into::into),
        align: parts.align,
        span,
    }
}

impl<'a> Sink<'a> for Builder {
    fn open(&mut self, container: Container, start: usize) {
        let children = match container {
            Container::Blockquote => Children::Blocks(Vec::new()),
            Container::Paragraph | Container::TableCell | Container::Inline(_) => {
                Children::Inlines(Vec::new())
            }
            Container::List { .. } => Children::Items(Vec::new()),
            Container::ListItem => Children::Item(Vec::new(), Vec::new()),
            Container::Table => Children::Rows(Vec::new()),
            Container::TableRow => Children::Cells(Vec::new()),
        };
        self.open.push(Open { start, children });
    }

    fn close(&mut self, container: Container, end: usize) {
        let Some(Open { start, children }) = self.open.pop() else {
            return;
        };
        let span = Span::new(start, end);
        match (container, children) {
            (Container::Paragraph, Children::Inlines(inlines)) => {
                self.push_block(Block::Paragraph { inlines, span });
            }
            (Container::Blockquote, Children::Blocks(children)) => {
                self.push_block(Block::Blockquote { children, span });
            }
            (Container::List { ordered }, Children::Items(items)) => {
                self.push_block(Block::List {
                    ordered,
                    items,
                    span,
                });
            }
            (Container::ListItem, Children::Item(inlines, children)) => {
                if let Some(Children::Items(items)) =
                    self.open.last_mut().map(|open| &mut open.children)
                {
                    items.push(ListItem {
                        inlines,
                        children,
                        span,
                    });
                }
            }
            (Container::Table, Children::Rows(rows)) => {
                self.push_block(Block::Table { rows, span });
            }
            (Container::TableRow, Children::Cells(cells)) => {
                let (is_header, closed_by) = self.row;
                if let Some(Children::Rows(rows)) =
                    self.open.last_mut().map(|open| &mut open.children)
                {
                    rows.push(TableRow {
                        cells,
                        is_header,
                        closed_by,
                        span,
                    });
                }
            }
            (Container::TableCell, Children::Inlines(inlines)) => {
                if let Some(props) = self.cell.take()
                    && let Some(Children::Cells(cells)) =
                        self.open.last_mut().map(|open| &mut open.children)
                {
                    cells.push(TableCell {
                        inlines,
                        is_header: props.is_header,
                        align: props.align,
                        colspan: props.colspan,
                        continues_above: props.continues_above,
                        span,
                    });
                }
            }
            (Container::Inline(mode), Children::Inlines(inlines)) => {
                let node = match mode {
                    Mode::Bold => Inline::Bold,
                    Mode::Italic => Inline::Italic,
                    Mode::Underline => Inline::Underline,
                    Mode::Code => Inline::Code,
                    Mode::Subscript => Inline::Subscript,
                    Mode::Superscript => Inline::Superscript,
                    Mode::Strikethrough => Inline::Strikethrough,
                    Mode::Footnote => Inline::Footnote,
                };
                self.push_inline(node(inlines, span));
            }
            _ => unreachable!("the machine closes containers in the order it opened them"),
        }
    }

    fn cell(&mut self, props: CellProps) {
        self.cell = Some(props);
    }

    fn row(&mut self, is_header: bool, closed_by: Option<Separator>) {
        self.row = (is_header, closed_by);
    }

    fn heading(&mut self, level: u8, text: Cow<'a, str>, span: Span) {
        self.push_block(Block::Heading {
            level,
            text: text.into_owned(),
            span,
        });
    }

    fn horizontal_rule(&mut self, span: Span) {
        self.push_block(Block::HorizontalRule(span));
    }

    fn preformatted(&mut self, content: Cow<'a, str>, span: Span) {
        self.push_block(Block::Preformatted {
            content: content.into_owned(),
            span,
        });
    }

    fn code(&mut self, code: CodeParts<'a>, span: Span) {
        let language = code.language.map(Into::into);
        let filename = code.filename.map(Into::into);
        let options = code.options.map(Into::into);
        let content = code.content.into_owned();
        self.push_block(if code.file {
            Block::FileBlock {
                language,
                filename,
                options,
                content,
                span,
            }
        } else {
            Block::CodeBlock {
                language,
                filename,
                options,
                content,
                span,
            }
        });
    }

    fn raw_block(&mut self, format: &'static str, content: Cow<'a, str>, span: Span) {
        self.push_block(Block::RawBlock {
            format: format.to_string(),
            content: content.into_owned(),
            span,
        });
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Text(text.into_owned(), span));
    }

    fn soft_break(&mut self, span: Span) {
        self.push_inline(Inline::SoftBreak(span));
    }

    fn line_break(&mut self, span: Span) {
        self.push_inline(Inline::LineBreak(span));
    }

    fn entity(&mut self, source: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Entity(source.into_owned(), span));
    }

    fn smiley(&mut self, source: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Smiley(source.into_owned(), span));
    }

    fn control_macro(&mut self, name: Cow<'a, str>, span: Span) {
        let name = name.into_owned();
        self.push_inline(Inline::Macro { name, span });
    }

    fn rss(&mut self, source: Cow<'a, str>, span: Span) {
        let source = source.into_owned();
        self.push_inline(Inline::Rss { source, span });
    }

    fn nowiki(&mut self, content: Cow<'a, str>, tag: bool, span: Span) {
        let content = content.into_owned();
        self.push_inline(Inline::Nowiki { content, tag, span });
    }

    fn raw_inline(&mut self, format: &'static str, content: Cow<'a, str>, span: Span) {
        self.push_inline(Inline::Raw {
            format: format.to_string(),
            content: content.into_owned(),
            span,
        });
    }

    fn link(
        &mut self,
        url: Cow<'a, str>,
        label: Option<(LabelParts<'a>, Span)>,
        syntax: LinkSyntax,
        span: Span,
    ) {
        self.push_inline(Inline::Link {
            url: url.into_owned(),
            label: label.map(|(label, span)| match label {
                LabelParts::Text(s) => LinkLabel::Text(s.into_owned(), span),
                LabelParts::Image(parts) => LinkLabel::Image(image(parts, span)),
            }),
            syntax,
            span,
        });
    }

    fn image(&mut self, parts: ImageParts<'a>, span: Span) {
        self.push_inline(Inline::Image(image(parts, span)));
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}
