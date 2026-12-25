//! AST reader.

use std::borrow::Cow;

use crate::ast::*;
use crate::batch::Feeder;
use crate::block::{self, Machine, Window};
use crate::inline::Phrase;
use crate::sink::{Construct, Sink};

pub(crate) fn parse(input: &[u8]) -> (JiraDoc, Vec<Diagnostic>) {
    match std::str::from_utf8(input) {
        Ok(s) => parse_str(s),
        Err(_) => {
            let mut feeder = Feeder::default();
            let mut tree = TreeBuilder::default();
            feeder.feed(input, &mut tree);
            feeder.finish(&mut tree);
            tree.finish(input.len())
        }
    }
}

/// Parse a Jira string into a [`JiraDoc`].
///
/// Parsing never fails: markup that isn't complete is kept as text or closed at the end of its
/// container, with a diagnostic.
pub fn parse_str(input: &str) -> (JiraDoc, Vec<Diagnostic>) {
    let mut machine = Machine::default();
    let mut tree = TreeBuilder::default();
    let window = Window::new(input, 0);
    let mut pos = 0;
    while pos < input.len() {
        let (end, next) = block::line_end(input, pos);
        machine.line(window, pos, end, &mut tree);
        pos = next;
    }
    machine.finish(window, &mut tree);
    tree.finish(input.len())
}

/// Builds nodes as the parser completes them.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    open: Vec<Node>,
    blocks: Vec<Block>,
    diagnostics: Vec<Diagnostic>,
}

/// A node whose children are being collected.
enum Node {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    QuoteLine(Vec<Inline>),
    Quote(Vec<Param>, Vec<Block>),
    Panel(Option<String>, Vec<Param>, Vec<Block>),
    List(ListMarker, Vec<ListItem>),
    Item(Vec<Block>),
    Table(Vec<TableRow>),
    Row(Vec<TableCell>),
    Cell(bool, Vec<Block>),
    Phrase(Phrase, Vec<Inline>),
    Link {
        url: String,
        title: Option<String>,
        form: LinkForm,
        children: Vec<Inline>,
    },
    Color(String, Vec<Inline>),
}

impl TreeBuilder {
    pub(crate) fn finish(self, len: usize) -> (JiraDoc, Vec<Diagnostic>) {
        let doc = JiraDoc {
            blocks: self.blocks,
            span: Span::new(0, len),
        };
        (doc, self.diagnostics)
    }

    fn block(&mut self, block: Block) {
        match self.open.last_mut() {
            Some(
                Node::Quote(_, children)
                | Node::Panel(_, _, children)
                | Node::Item(children)
                | Node::Cell(_, children),
            ) => children.push(block),
            _ => self.blocks.push(block),
        }
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(
            Node::Paragraph(children)
            | Node::Heading(_, children)
            | Node::QuoteLine(children)
            | Node::Phrase(_, children)
            | Node::Link { children, .. }
            | Node::Color(_, children),
        ) = self.open.last_mut()
        {
            children.push(inline);
        }
    }
}

impl<'s> Sink<'s> for TreeBuilder {
    fn start_paragraph(&mut self, _: usize) {
        self.open.push(Node::Paragraph(Vec::new()));
    }

    fn start_heading(&mut self, level: u8, _: usize) {
        self.open.push(Node::Heading(level, Vec::new()));
    }

    fn start_quote_line(&mut self, _: usize) {
        self.open.push(Node::QuoteLine(Vec::new()));
    }

    fn start_quote(&mut self, params: Vec<Param>, _: usize) {
        self.open.push(Node::Quote(params, Vec::new()));
    }

    fn start_panel(&mut self, title: Option<String>, params: Vec<Param>, _: usize) {
        self.open.push(Node::Panel(title, params, Vec::new()));
    }

    fn start_list(&mut self, marker: ListMarker, _: usize) {
        self.open.push(Node::List(marker, Vec::new()));
    }

    fn start_item(&mut self, _: usize) {
        self.open.push(Node::Item(Vec::new()));
    }

    fn start_table(&mut self, _: usize) {
        self.open.push(Node::Table(Vec::new()));
    }

    fn start_row(&mut self, _: usize) {
        self.open.push(Node::Row(Vec::new()));
    }

    fn start_cell(&mut self, is_header: bool, _: usize) {
        self.open.push(Node::Cell(is_header, Vec::new()));
    }

    fn start_phrase(&mut self, phrase: Phrase, _: usize) {
        self.open.push(Node::Phrase(phrase, Vec::new()));
    }

    fn start_link(
        &mut self,
        url: Cow<'s, str>,
        title: Option<Cow<'s, str>>,
        form: LinkForm,
        _: usize,
    ) {
        self.open.push(Node::Link {
            url: url.into_owned(),
            title: title.map(Cow::into_owned),
            form,
            children: Vec::new(),
        });
    }

    fn start_color(&mut self, color: Cow<'s, str>, _: usize) {
        self.open.push(Node::Color(color.into_owned(), Vec::new()));
    }

    fn end(&mut self, _: Construct, span: Span) {
        let Some(node) = self.open.pop() else { return };
        match node {
            Node::Paragraph(inlines) => self.block(Block::Paragraph { inlines, span }),
            Node::Heading(level, inlines) => self.block(Block::Heading {
                level,
                inlines,
                span,
            }),
            Node::QuoteLine(inlines) => self.block(Block::QuoteLine { inlines, span }),
            Node::Quote(params, children) => self.block(Block::Blockquote {
                params,
                children,
                span,
            }),
            Node::Panel(title, params, children) => self.block(Block::Panel {
                title,
                params,
                children,
                span,
            }),
            Node::List(marker, items) => self.block(Block::List {
                marker,
                items,
                span,
            }),
            Node::Item(children) => {
                if let Some(Node::List(_, items)) = self.open.last_mut() {
                    items.push(ListItem { children, span });
                }
            }
            Node::Table(rows) => self.block(Block::Table { rows, span }),
            Node::Row(cells) => {
                if let Some(Node::Table(rows)) = self.open.last_mut() {
                    rows.push(TableRow { cells, span });
                }
            }
            Node::Cell(is_header, children) => {
                if let Some(Node::Row(cells)) = self.open.last_mut() {
                    cells.push(TableCell {
                        is_header,
                        children,
                        span,
                    });
                }
            }
            Node::Phrase(phrase, children) => self.inline(match phrase {
                Phrase::Bold => Inline::Bold(children, span),
                Phrase::Italic => Inline::Italic(children, span),
                Phrase::Underline => Inline::Underline(children, span),
                Phrase::Strikethrough => Inline::Strikethrough(children, span),
                Phrase::Superscript => Inline::Superscript(children, span),
                Phrase::Subscript => Inline::Subscript(children, span),
                Phrase::Citation => Inline::Citation(children, span),
            }),
            Node::Link {
                url,
                title,
                form,
                children,
            } => self.inline(Inline::Link {
                url,
                title,
                form,
                children,
                span,
            }),
            Node::Color(color, children) => self.inline(Inline::ColorSpan {
                color,
                children,
                span,
            }),
        }
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        params: Vec<Param>,
        content: &'s str,
        span: Span,
    ) {
        self.block(Block::CodeBlock {
            content: content.to_string(),
            language,
            params,
            span,
        });
    }

    fn noformat(&mut self, params: Vec<Param>, content: &'s str, span: Span) {
        self.block(Block::Noformat {
            content: content.to_string(),
            params,
            span,
        });
    }

    fn rule(&mut self, span: Span) {
        self.block(Block::HorizontalRule { span });
    }

    fn text(&mut self, text: Cow<'s, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }

    fn code(&mut self, content: Cow<'s, str>, span: Span) {
        self.inline(Inline::Code(content.into_owned(), span));
    }

    fn image(&mut self, url: Cow<'s, str>, attributes: Vec<Param>, span: Span) {
        self.inline(Inline::Image {
            url: url.into_owned(),
            attributes,
            span,
        });
    }

    fn mention(&mut self, name: Cow<'s, str>, span: Span) {
        self.inline(Inline::Mention(name.into_owned(), span));
    }

    fn anchor(&mut self, name: Cow<'s, str>, span: Span) {
        self.inline(Inline::Anchor(name.into_owned(), span));
    }

    fn line_break(&mut self, span: Span) {
        self.inline(Inline::LineBreak(span));
    }

    fn newline(&mut self, span: Span) {
        self.inline(Inline::Newline(span));
    }

    fn en_dash(&mut self, span: Span) {
        self.inline(Inline::EnDash(span));
    }

    fn em_dash(&mut self, span: Span) {
        self.inline(Inline::EmDash(span));
    }

    fn emoticon(&mut self, source: &'s str, span: Span) {
        self.inline(Inline::Emoticon(source.to_string(), span));
    }

    fn entity(&mut self, source: &'s str, span: Span) {
        self.inline(Inline::Entity(source.to_string(), span));
    }

    fn raw_macro(&mut self, source: &'s str, span: Span) {
        self.inline(Inline::Macro(source.to_string(), span));
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}
