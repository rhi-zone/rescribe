//! Builds the AST while the input is read.

use std::borrow::Cow;

use rescribe_format_api::{Diagnostic, Severity, Span};

use crate::ast::*;
use crate::sink::{Delimiter, End, Script, Sink};

/// Each open construct has a frame that collects its children.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    blocks: Vec<Block>,
    frames: Vec<Frame>,
    diagnostics: Vec<Diagnostic>,
}

/// A construct whose end has not been reached. `node` is complete except for
/// its children and the end of its span.
struct Frame {
    node: Node,
    start: usize,
    inlines: Vec<Inline>,
    blocks: Vec<Block>,
}

enum Node {
    Block(Block),
    Inline(Inline),
    Item(ListItem),
    Definition(DefinitionItem),
    Term,
    Desc,
    Row(TableRow),
    Cell,
}

impl TreeBuilder {
    pub(crate) fn finish(self, end: usize) -> (TikiwikiDoc, Vec<Diagnostic>) {
        let doc = TikiwikiDoc {
            blocks: self.blocks,
            span: Span::new(0, end),
        };
        (doc, self.diagnostics)
    }

    fn open(&mut self, node: Node, span: Span) {
        self.frames.push(Frame {
            node,
            start: span.start,
            inlines: Vec::new(),
            blocks: Vec::new(),
        });
    }

    fn open_block(&mut self, block: Block, span: Span) {
        self.open(Node::Block(block), span);
    }

    fn open_inline(&mut self, inline: Inline, span: Span) {
        self.open(Node::Inline(inline), span);
    }

    fn block(&mut self, block: Block) {
        match self.frames.last_mut() {
            Some(frame) => frame.blocks.push(block),
            None => self.blocks.push(block),
        }
    }

    fn inline(&mut self, inline: Inline) {
        if let Some(frame) = self.frames.last_mut() {
            frame.inlines.push(inline);
        }
    }

    fn parent(&mut self) -> Option<&mut Node> {
        self.frames.last_mut().map(|f| &mut f.node)
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn diagnostic(&mut self, code: &'static str, message: &str, span: Span) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_code(code)
                .with_span(span),
        );
    }

    fn end(&mut self, _: End, span: Span) {
        let Some(Frame {
            node,
            start,
            inlines: children,
            blocks: child_blocks,
        }) = self.frames.pop()
        else {
            return;
        };
        let full = Span::new(start, span.end);
        match node {
            Node::Block(mut block) => {
                match &mut block {
                    Block::Paragraph { inlines, span }
                    | Block::Heading { inlines, span, .. }
                    | Block::TitleBar { inlines, span } => {
                        *inlines = children;
                        *span = full;
                    }
                    Block::Blockquote { blocks, span, .. }
                    | Block::Container { blocks, span, .. } => {
                        *blocks = child_blocks;
                        *span = full;
                    }
                    Block::List { span, .. }
                    | Block::DefinitionList { span, .. }
                    | Block::Table { span, .. } => *span = full,
                    Block::CodeBlock { .. }
                    | Block::Preformatted { .. }
                    | Block::HorizontalRule { .. }
                    | Block::PageBreak { .. } => {}
                }
                self.block(block);
            }
            Node::Inline(mut inline) => {
                match &mut inline {
                    Inline::Bold(c, span)
                    | Inline::Italic(c, span)
                    | Inline::Underline(c, span)
                    | Inline::Strikethrough(c, span)
                    | Inline::Superscript(c, span)
                    | Inline::Subscript(c, span)
                    | Inline::Box(c, span)
                    | Inline::Center(c, span)
                    | Inline::Color {
                        children: c, span, ..
                    }
                    | Inline::Link {
                        children: c, span, ..
                    }
                    | Inline::WikiLink {
                        children: c, span, ..
                    } => {
                        *c = children;
                        *span = full;
                    }
                    _ => {}
                }
                self.inline(inline);
            }
            Node::Item(mut item) => {
                item.inlines = children;
                item.children = child_blocks;
                item.span = full;
                if let Some(Node::Block(Block::List { items, .. })) = self.parent() {
                    items.push(item);
                }
            }
            Node::Definition(mut item) => {
                item.span = full;
                if let Some(Node::Block(Block::DefinitionList { items, .. })) = self.parent() {
                    items.push(item);
                }
            }
            Node::Term => {
                if let Some(Node::Definition(item)) = self.parent() {
                    item.term = children;
                }
            }
            Node::Desc => {
                if let Some(Node::Definition(item)) = self.parent() {
                    item.desc = children;
                }
            }
            Node::Row(mut row) => {
                row.span = full;
                if let Some(Node::Block(Block::Table { rows, .. })) = self.parent() {
                    rows.push(row);
                }
            }
            Node::Cell => {
                if let Some(Node::Row(row)) = self.parent() {
                    row.cells.push(TableCell {
                        inlines: children,
                        span: full,
                    });
                }
            }
        }
    }

    fn start_paragraph(&mut self, span: Span) {
        let inlines = Vec::new();
        self.open_block(Block::Paragraph { inlines, span }, span);
    }

    fn start_heading(
        &mut self,
        level: u8,
        fold: Option<Fold>,
        numbering: HeadingNumbering,
        span: Span,
    ) {
        let heading = Block::Heading {
            level,
            fold,
            numbering,
            inlines: Vec::new(),
            span,
        };
        self.open_block(heading, span);
    }

    fn start_title_bar(&mut self, span: Span) {
        let inlines = Vec::new();
        self.open_block(Block::TitleBar { inlines, span }, span);
    }

    fn start_blockquote(&mut self, params: Params, span: Span) {
        let quote = Block::Blockquote {
            params,
            blocks: Vec::new(),
            span,
        };
        self.open_block(quote, span);
    }

    fn start_container(&mut self, kind: ContainerKind, params: Params, span: Span) {
        let container = Block::Container {
            kind,
            params,
            blocks: Vec::new(),
            span,
        };
        self.open_block(container, span);
    }

    fn start_list(&mut self, ordered: bool, span: Span) {
        let list = Block::List {
            ordered,
            items: Vec::new(),
            span,
        };
        self.open_block(list, span);
    }

    fn start_list_item(&mut self, implicit: bool, fold: Option<Fold>, span: Span) {
        let item = ListItem {
            implicit,
            fold,
            ..ListItem::default()
        };
        self.open(Node::Item(item), span);
    }

    fn start_definition_list(&mut self, span: Span) {
        let items = Vec::new();
        self.open_block(Block::DefinitionList { items, span }, span);
    }

    fn start_definition_item(&mut self, span: Span) {
        self.open(Node::Definition(DefinitionItem::default()), span);
    }

    fn start_definition_term(&mut self, span: Span) {
        self.open(Node::Term, span);
    }

    fn start_definition_desc(&mut self, span: Span) {
        self.open(Node::Desc, span);
    }

    fn start_table(&mut self, span: Span) {
        let rows = Vec::new();
        self.open_block(Block::Table { rows, span }, span);
    }

    fn start_table_row(&mut self, delimiter: RowDelimiter, span: Span) {
        let row = TableRow {
            delimiter,
            ..TableRow::default()
        };
        self.open(Node::Row(row), span);
    }

    fn start_table_cell(&mut self, span: Span) {
        self.open(Node::Cell, span);
    }

    fn code_block(&mut self, params: Params, content: &'a str, span: Span) {
        let content = content.to_string();
        self.block(Block::CodeBlock {
            params,
            content,
            span,
        });
    }

    fn preformatted(&mut self, wiki: bool, content: &'a str, span: Span) {
        let content = content.to_string();
        self.block(Block::Preformatted {
            wiki,
            content,
            span,
        });
    }

    fn horizontal_rule(&mut self, width: usize, span: Span) {
        self.block(Block::HorizontalRule { width, span });
    }

    fn page_break(&mut self, span: Span) {
        self.block(Block::PageBreak { span });
    }

    fn start_delimited(&mut self, delimiter: Delimiter, span: Span) {
        let children = Vec::new();
        let inline = match delimiter {
            Delimiter::Bold => Inline::Bold(children, span),
            Delimiter::Italic => Inline::Italic(children, span),
            Delimiter::Underline => Inline::Underline(children, span),
            Delimiter::Strikethrough => Inline::Strikethrough(children, span),
            Delimiter::Box => Inline::Box(children, span),
            Delimiter::Center => Inline::Center(children, span),
            Delimiter::Color => return self.start_color("", None, span),
        };
        self.open_inline(inline, span);
    }

    fn start_color(&mut self, foreground: &'a str, background: Option<&'a str>, span: Span) {
        let color = Inline::Color {
            foreground: foreground.to_string(),
            background: background.map(str::to_string),
            children: Vec::new(),
            span,
        };
        self.open_inline(color, span);
    }

    fn start_script(&mut self, script: Script, span: Span) {
        let children = Vec::new();
        let inline = match script {
            Script::Super => Inline::Superscript(children, span),
            Script::Sub => Inline::Subscript(children, span),
        };
        self.open_inline(inline, span);
    }

    fn start_link(&mut self, url: Cow<'a, str>, relation: Option<Cow<'a, str>>, span: Span) {
        let link = Inline::Link {
            url: url.into_owned(),
            children: Vec::new(),
            relation: relation.map(Cow::into_owned),
            span,
        };
        self.open_inline(link, span);
    }

    fn start_wiki_link(
        &mut self,
        page: Cow<'a, str>,
        anchor: Option<Cow<'a, str>>,
        relation: Option<&'a str>,
        span: Span,
    ) {
        let link = Inline::WikiLink {
            page: page.into_owned(),
            anchor: anchor.map(Cow::into_owned),
            relation: relation.map(str::to_string),
            children: Vec::new(),
            span,
        };
        self.open_inline(link, span);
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

    fn inline_code(&mut self, content: Cow<'a, str>, span: Span) {
        self.inline(Inline::Code(content.into_owned(), span));
    }

    fn image(&mut self, url: String, alt: String, params: Params, span: Span) {
        self.inline(Inline::Image {
            url,
            alt,
            params,
            span,
        });
    }

    fn nowiki(&mut self, content: &'a str, span: Span) {
        self.inline(Inline::Nowiki(content.to_string(), span));
    }

    fn inline_preformatted(&mut self, wiki: bool, content: &'a str, span: Span) {
        let content = content.to_string();
        self.inline(Inline::Preformatted {
            wiki,
            content,
            span,
        });
    }

    fn comment(&mut self, html: bool, content: &'a str, span: Span) {
        let content = content.to_string();
        self.inline(Inline::Comment {
            html,
            content,
            span,
        });
    }

    fn char_ref(&mut self, source: &'a str, ch: char, span: Span) {
        let source = source.to_string();
        self.inline(Inline::CharRef { source, ch, span });
    }

    fn plugin(&mut self, name: &'a str, args: &'a str, body: Option<&'a str>, span: Span) {
        self.inline(Inline::Plugin {
            name: name.to_string(),
            args: args.to_string(),
            body: body.map(str::to_string),
            span,
        });
    }
}
