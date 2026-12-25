//! AST reader.

use crate::ast::{
    Block, DefinitionItem, DefinitionKind, Diagnostic, HtmlTag, Inline, LinkKind, ListItem,
    MediawikiDoc, Span, TableCaption, TableCell, TableRow,
};
use crate::block::Parser;
use crate::lex::Src;
use crate::sink::{Container, Sink, Str};

/// Parse MediaWiki markup. Never fails; invalid UTF-8 becomes U+FFFD.
pub fn parse(input: &[u8]) -> (MediawikiDoc, Vec<Diagnostic>) {
    let mut tree = TreeBuilder::default();
    let mut parser = Parser::default();
    while parser.step(Src::new(input, 0), input.len(), true, &mut tree) {}
    tree.finish(input.len())
}

/// Parse MediaWiki markup from a string.
pub fn parse_str(input: &str) -> (MediawikiDoc, Vec<Diagnostic>) {
    parse(input.as_bytes())
}

/// An open node. Children are added to it in place.
enum Node {
    Block(Block),
    Inline(Inline),
    Item(ListItem),
    Definition(DefinitionItem),
    Caption(TableCaption),
    Row(TableRow),
    Cell(TableCell),
}

impl Node {
    fn span_mut(&mut self) -> &mut Span {
        match self {
            Node::Block(b) => b.span_mut(),
            Node::Inline(i) => i.span_mut(),
            Node::Item(i) => &mut i.span,
            Node::Definition(d) => &mut d.span,
            Node::Caption(c) => &mut c.span,
            Node::Row(r) => &mut r.span,
            Node::Cell(c) => &mut c.span,
        }
    }
}

/// Constructs the tree as the parser reports its parts.
#[derive(Default)]
pub(crate) struct TreeBuilder {
    root: Vec<Block>,
    stack: Vec<Node>,
    diagnostics: Vec<Diagnostic>,
}

impl TreeBuilder {
    pub fn finish(self, len: usize) -> (MediawikiDoc, Vec<Diagnostic>) {
        let doc = MediawikiDoc {
            blocks: self.root,
            span: Span::new(0, len),
        };
        (doc, self.diagnostics)
    }

    fn block(&mut self, block: Block) {
        let blocks = match self.stack.last_mut() {
            Some(Node::Block(
                Block::Blockquote { children, .. } | Block::HtmlBlock { children, .. },
            )) => children,
            Some(Node::Item(item)) => &mut item.blocks,
            Some(Node::Definition(item)) => &mut item.blocks,
            Some(Node::Cell(cell)) => &mut cell.blocks,
            _ => &mut self.root,
        };
        blocks.push(block);
    }

    fn inline(&mut self, inline: Inline) {
        let inlines = match self.stack.last_mut() {
            Some(Node::Block(
                Block::Paragraph { inlines, .. }
                | Block::Heading { inlines, .. }
                | Block::Preformatted { inlines, .. },
            )) => inlines,
            Some(Node::Caption(caption)) => &mut caption.inlines,
            Some(Node::Inline(parent)) => match parent.children_mut() {
                Some(children) => children,
                None => return,
            },
            _ => return,
        };
        inlines.push(inline);
    }

    fn open_block(&mut self, block: Block) {
        self.stack.push(Node::Block(block));
    }

    fn open_inline(&mut self, inline: Inline) {
        self.stack.push(Node::Inline(inline));
    }

    fn close(&mut self, end: usize) {
        let Some(mut node) = self.stack.pop() else {
            return;
        };
        node.span_mut().end = end;
        match (node, self.stack.last_mut()) {
            (Node::Block(b), _) => self.block(b),
            (Node::Inline(i), _) => self.inline(i),
            (Node::Item(i), Some(Node::Block(Block::List { items, .. }))) => items.push(i),
            (Node::Definition(d), Some(Node::Block(Block::DefinitionList { items, .. }))) => {
                items.push(d);
            }
            (Node::Caption(mut c), Some(Node::Block(Block::Table { captions, rows, .. }))) => {
                c.row = rows.len();
                captions.push(c);
            }
            (Node::Row(r), Some(Node::Block(Block::Table { rows, .. }))) => rows.push(r),
            (Node::Cell(c), Some(Node::Row(row))) => row.cells.push(c),
            _ => {}
        }
    }
}

fn own(tag: Option<HtmlTag<'_>>) -> Option<HtmlTag<'static>> {
    tag.map(HtmlTag::into_owned)
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start_paragraph(&mut self, span: Span) {
        let inlines = Vec::new();
        self.open_block(Block::Paragraph { inlines, span });
    }

    fn start_heading(&mut self, level: u8, span: Span) {
        self.open_block(Block::Heading {
            level,
            inlines: Vec::new(),
            span,
        });
    }

    fn start_preformatted(&mut self, span: Span) {
        let inlines = Vec::new();
        self.open_block(Block::Preformatted { inlines, span });
    }

    fn start_blockquote(&mut self, attrs: Str<'a>, span: Span) {
        self.open_block(Block::Blockquote {
            attrs: attrs.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_html_block(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.open_block(Block::HtmlBlock {
            tag: tag.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_list(&mut self, ordered: bool, span: Span) {
        self.open_block(Block::List {
            ordered,
            items: Vec::new(),
            span,
        });
    }

    fn start_list_item(&mut self, span: Span) {
        let blocks = Vec::new();
        self.stack.push(Node::Item(ListItem { blocks, span }));
    }

    fn start_definition_list(&mut self, span: Span) {
        let items = Vec::new();
        self.open_block(Block::DefinitionList { items, span });
    }

    fn start_definition_term(&mut self, span: Span) {
        self.stack.push(Node::Definition(DefinitionItem {
            kind: DefinitionKind::Term,
            blocks: Vec::new(),
            span,
        }));
    }

    fn start_definition_desc(&mut self, same_line: bool, span: Span) {
        self.stack.push(Node::Definition(DefinitionItem {
            kind: DefinitionKind::Description { same_line },
            blocks: Vec::new(),
            span,
        }));
    }

    fn start_table(&mut self, attrs: Str<'a>, span: Span) {
        self.open_block(Block::Table {
            attrs: attrs.into_owned(),
            captions: Vec::new(),
            rows: Vec::new(),
            span,
        });
    }

    fn start_table_caption(&mut self, attrs: Str<'a>, span: Span) {
        self.stack.push(Node::Caption(TableCaption {
            attrs: attrs.into_owned(),
            inlines: Vec::new(),
            row: 0,
            span,
        }));
    }

    fn start_table_row(&mut self, marker: bool, attrs: Str<'a>, span: Span) {
        self.stack.push(Node::Row(TableRow {
            marker,
            attrs: attrs.into_owned(),
            cells: Vec::new(),
            span,
        }));
    }

    fn start_table_cell(&mut self, is_header: bool, same_line: bool, attrs: Str<'a>, span: Span) {
        self.stack.push(Node::Cell(TableCell {
            is_header,
            same_line,
            attrs: attrs.into_owned(),
            blocks: Vec::new(),
            span,
        }));
    }

    fn start_bold(&mut self, tag: Option<HtmlTag<'a>>, span: Span) {
        self.open_inline(Inline::Bold {
            tag: own(tag),
            children: Vec::new(),
            span,
        });
    }

    fn start_italic(&mut self, tag: Option<HtmlTag<'a>>, span: Span) {
        self.open_inline(Inline::Italic {
            tag: own(tag),
            children: Vec::new(),
            span,
        });
    }

    fn start_strikeout(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.open_inline(Inline::Strikeout {
            tag: tag.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_underline(&mut self, attrs: Str<'a>, span: Span) {
        self.open_inline(Inline::Underline {
            attrs: attrs.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_subscript(&mut self, attrs: Str<'a>, span: Span) {
        self.open_inline(Inline::Subscript {
            attrs: attrs.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_superscript(&mut self, attrs: Str<'a>, span: Span) {
        self.open_inline(Inline::Superscript {
            attrs: attrs.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_code(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.open_inline(Inline::Code {
            tag: tag.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_html(&mut self, tag: HtmlTag<'a>, span: Span) {
        self.open_inline(Inline::Html {
            tag: tag.into_owned(),
            children: Vec::new(),
            span,
        });
    }

    fn start_link(&mut self, kind: LinkKind, target: Str<'a>, span: Span) {
        self.open_inline(Inline::Link {
            kind,
            target: target.into_owned(),
            children: Vec::new(),
            trail: String::new(),
            span,
        });
    }

    fn start_image(
        &mut self,
        namespace: Str<'a>,
        target: Str<'a>,
        options: Vec<Str<'a>>,
        span: Span,
    ) {
        self.open_inline(Inline::Image {
            namespace: namespace.into_owned(),
            target: target.into_owned(),
            options: options.into_iter().map(Str::into_owned).collect(),
            caption: Vec::new(),
            span,
        });
    }

    fn start_footnote(&mut self, label: Str<'a>, attrs: Str<'a>, span: Span) {
        self.open_inline(Inline::FootnoteRef {
            label: label.into_owned(),
            attrs: attrs.into_owned(),
            content: Some(Vec::new()),
            span,
        });
    }

    fn end(&mut self, _container: Container, span: Span) {
        self.close(span.end);
    }

    fn end_link(&mut self, text: Str<'a>, span: Span) {
        if let Some(Node::Inline(Inline::Link { trail, .. })) = self.stack.last_mut() {
            *trail = text.into_owned();
        }
        self.close(span.end);
    }

    fn code_block(
        &mut self,
        tag: &'static str,
        language: Option<Str<'a>>,
        attrs: Str<'a>,
        content: Str<'a>,
        span: Span,
    ) {
        self.block(Block::CodeBlock {
            tag: tag.to_string(),
            language: language.map(Str::into_owned),
            attrs: attrs.into_owned(),
            content: content.into_owned(),
            span,
        });
    }

    fn pre_block(&mut self, attrs: Str<'a>, content: Str<'a>, span: Span) {
        self.block(Block::PreBlock {
            attrs: attrs.into_owned(),
            content: content.into_owned(),
            span,
        });
    }

    fn block_comment(&mut self, content: Str<'a>, span: Span) {
        let content = content.into_owned();
        self.block(Block::Comment { content, span });
    }

    fn redirect(&mut self, target: Str<'a>, span: Span) {
        let target = target.into_owned();
        self.block(Block::Redirect { target, span });
    }

    fn horizontal_rule(&mut self, tag: Option<HtmlTag<'a>>, span: Span) {
        self.block(Block::HorizontalRule {
            tag: own(tag),
            span,
        });
    }

    fn text(&mut self, text: Str<'a>, span: Span) {
        let text = text.into_owned();
        self.inline(Inline::Text { text, span });
    }

    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak { span });
    }

    fn line_break(&mut self, attrs: Str<'a>, span: Span) {
        let attrs = attrs.into_owned();
        self.inline(Inline::LineBreak { attrs, span });
    }

    fn footnote_ref(&mut self, label: Str<'a>, attrs: Str<'a>, span: Span) {
        self.inline(Inline::FootnoteRef {
            label: label.into_owned(),
            attrs: attrs.into_owned(),
            content: None,
            span,
        });
    }

    fn math_inline(&mut self, attrs: Str<'a>, source: Str<'a>, span: Span) {
        self.inline(Inline::MathInline {
            attrs: attrs.into_owned(),
            source: source.into_owned(),
            span,
        });
    }

    fn template(&mut self, content: Str<'a>, span: Span) {
        let content = content.into_owned();
        self.inline(Inline::Template { content, span });
    }

    fn nowiki(&mut self, content: Str<'a>, span: Span) {
        let content = content.into_owned();
        self.inline(Inline::Nowiki { content, span });
    }

    fn magic_word(&mut self, word: Str<'a>, span: Span) {
        let word = word.into_owned();
        self.inline(Inline::MagicWord { word, span });
    }

    fn inline_comment(&mut self, content: Str<'a>, span: Span) {
        let content = content.into_owned();
        self.inline(Inline::Comment { content, span });
    }

    fn extension(&mut self, tag: HtmlTag<'a>, content: Option<Str<'a>>, span: Span) {
        self.inline(Inline::Extension {
            tag: tag.into_owned(),
            content: content.map(Str::into_owned),
            span,
        });
    }

    fn raw_inline(&mut self, content: Str<'a>, span: Span) {
        let content = content.into_owned();
        self.inline(Inline::RawInline { content, span });
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}
