//! Tree builder: makes nodes and puts finished ones into their parents.

use crate::ast::{
    Alignment, Attribute, Block, BlockForm, CodeFence, Definition, DefinitionItem, Diagnostic,
    Inline, ListItem, MarkuaDoc, MathFormat, QuizItemKind, ReferenceForm, Span, Substitution,
    TableCell, TableRow,
};
use crate::block::{BlockParser, LineSplitter};
use crate::content::Line;
use crate::sink::{Sink, Style};
use std::borrow::Cow;

/// Parse a Markua string.
///
/// Every input is a document. What is malformed stays in it as text or as raw
/// content, and is reported in the diagnostics.
pub fn parse_str(input: &str) -> (MarkuaDoc, Vec<Diagnostic>) {
    parse(input.as_bytes())
}

pub(crate) fn parse(input: &[u8]) -> (MarkuaDoc, Vec<Diagnostic>) {
    let mut parser = BlockParser::default();
    let mut tree = TreeBuilder::default();
    let mut lines = LineSplitter::default();
    while let Some((bytes, start)) = lines.next(input) {
        parser.line(&Line::new(bytes, start), &mut tree);
    }
    parser.finish(&mut tree);
    tree.finish(input.len())
}

/// A node whose end has not come yet, with the children it has so far.
enum Open {
    Block(Block),
    Inline(Inline),
    List {
        ordered: bool,
        marker: char,
        items: Vec<ListItem>,
        /// A blank line came after the last item.
        blank: bool,
    },
    Item(ListItem),
    DefinitionList(Vec<DefinitionItem>),
    Term(DefinitionItem),
    Definition(Definition),
    Row(TableRow),
    Cell(TableCell),
}

#[derive(Default)]
pub(crate) struct TreeBuilder {
    blocks: Vec<Block>,
    open: Vec<Open>,
    diagnostics: Vec<Diagnostic>,
}

impl TreeBuilder {
    pub fn finish(self, len: usize) -> (MarkuaDoc, Vec<Diagnostic>) {
        let doc = MarkuaDoc {
            blocks: self.blocks,
            span: Span::new(0, len),
        };
        (doc, self.diagnostics)
    }

    fn block(&mut self, block: Block) {
        let siblings = match self.open.last_mut() {
            Some(Open::Block(
                Block::Blockquote { children, .. }
                | Block::SpecialBlock { children, .. }
                | Block::FootnoteDefinition { children, .. }
                | Block::QuizHint { children, .. }
                | Block::WrittenAnswer { children, .. },
            ))
            | Some(Open::Item(ListItem { children, .. }))
            | Some(Open::Definition(Definition { children, .. })) => children,
            _ => &mut self.blocks,
        };
        siblings.push(block);
    }

    fn inline(&mut self, inline: Inline) {
        let siblings = match self.open.last_mut() {
            Some(Open::Block(
                Block::Paragraph { inlines, .. }
                | Block::Heading { inlines, .. }
                | Block::QuizItem { inlines, .. },
            ))
            | Some(Open::Term(DefinitionItem { term: inlines, .. }))
            | Some(Open::Cell(TableCell { inlines, .. })) => inlines,
            Some(Open::Inline(
                Inline::Strong { children, .. }
                | Inline::Emphasis { children, .. }
                | Inline::Link { children, .. }
                | Inline::Image { alt: children, .. }
                | Inline::Reference { children, .. }
                | Inline::Underline(children, _)
                | Inline::Strikethrough(children, _)
                | Inline::Subscript(children, _)
                | Inline::Superscript(children, _)
                | Inline::Span(children, _),
            )) => children,
            _ => return,
        };
        siblings.push(inline);
    }

    fn open_block(&mut self, block: Block) {
        self.open.push(Open::Block(block));
    }

    fn open_inline(&mut self, inline: Inline) {
        self.open.push(Open::Inline(inline));
    }

    /// Finish the innermost open node.
    fn end(&mut self, end: Span) {
        match self.open.pop() {
            Some(Open::Block(mut block)) => {
                if let Block::Blockquote { span, .. }
                | Block::SpecialBlock { span, .. }
                | Block::FootnoteDefinition { span, .. }
                | Block::QuizHint { span, .. }
                | Block::WrittenAnswer { span, .. }
                | Block::Table { span, .. } = &mut block
                {
                    *span = end;
                }
                self.block(block);
            }
            Some(Open::Inline(inline)) => self.inline(inline),
            Some(Open::List {
                ordered,
                marker,
                items,
                ..
            }) => self.block(Block::List {
                ordered,
                marker,
                items,
                span: end,
            }),
            Some(Open::Item(mut item)) => {
                item.span = end;
                if let Some(Open::List { items, .. }) = self.open.last_mut() {
                    items.push(item);
                }
            }
            Some(Open::DefinitionList(items)) => {
                self.block(Block::DefinitionList { items, span: end });
            }
            Some(Open::Term(item)) => {
                if let Some(Open::DefinitionList(items)) = self.open.last_mut() {
                    items.push(item);
                }
            }
            Some(Open::Definition(mut definition)) => {
                definition.span = end;
                if let Some(Open::DefinitionList(items)) = self.open.last_mut()
                    && let Some(item) = items.last_mut()
                {
                    item.span.end = end.end;
                    item.definitions.push(definition);
                }
            }
            Some(Open::Row(row)) => {
                if let Some(Open::Block(Block::Table { rows, .. })) = self.open.last_mut() {
                    rows.push(row);
                }
            }
            Some(Open::Cell(cell)) => {
                if let Some(Open::Row(row)) = self.open.last_mut() {
                    row.cells.push(cell);
                }
            }
            None => {}
        }
    }
}

macro_rules! end {
    ($($method:ident)*) => {
        $(fn $method(&mut self, span: Span) {
            self.end(span);
        })*
    };
}

impl Sink for TreeBuilder {
    end! {
        end_paragraph end_heading end_blockquote end_special_block end_list end_list_item
        end_definition_list end_definition_term end_definition end_footnote_definition
        end_table end_table_row end_table_cell end_quiz_item end_quiz_hint end_written_answer
        end_span end_link end_image end_reference
    }

    fn end_style(&mut self, _style: Style, span: Span) {
        self.end(span);
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    fn start_paragraph(&mut self, span: Span) {
        self.open_block(Block::Paragraph {
            inlines: Vec::new(),
            span,
        });
    }

    fn start_heading(&mut self, level: u8, setext: bool, span: Span) {
        self.open_block(Block::Heading {
            level,
            setext,
            inlines: Vec::new(),
            span,
        });
    }

    fn start_blockquote(&mut self, form: BlockForm, attributes: Vec<Attribute>, _at: usize) {
        self.open_block(Block::Blockquote {
            form,
            attributes,
            children: Vec::new(),
            span: Span::NONE,
        });
    }

    fn start_special_block(
        &mut self,
        name: &str,
        form: BlockForm,
        attributes: Vec<Attribute>,
        _at: usize,
    ) {
        self.open_block(Block::SpecialBlock {
            block_type: name.to_string(),
            form,
            attributes,
            children: Vec::new(),
            span: Span::NONE,
        });
    }

    fn start_list(&mut self, ordered: bool, marker: char, _at: usize) {
        self.open.push(Open::List {
            ordered,
            marker,
            items: Vec::new(),
            blank: false,
        });
    }

    fn start_list_item(&mut self, number: Option<u32>, _at: usize) {
        let preceded_by_blank = match self.open.last_mut() {
            Some(Open::List { blank, .. }) => std::mem::take(blank),
            _ => false,
        };
        self.open.push(Open::Item(ListItem {
            number,
            preceded_by_blank,
            ..ListItem::default()
        }));
    }

    fn blank_line(&mut self) {
        match self.open.last_mut() {
            Some(Open::Item(item)) => item.gaps.push(item.children.len()),
            Some(Open::List { blank, .. }) => *blank = true,
            _ => {}
        }
    }

    fn start_definition_list(&mut self, _at: usize) {
        self.open.push(Open::DefinitionList(Vec::new()));
    }

    fn start_definition_term(&mut self, span: Span) {
        self.open.push(Open::Term(DefinitionItem {
            span,
            ..DefinitionItem::default()
        }));
    }

    fn start_definition(&mut self, _at: usize) {
        self.open.push(Open::Definition(Definition::default()));
    }

    fn start_footnote_definition(&mut self, label: &str, endnote: bool, _at: usize) {
        self.open_block(Block::FootnoteDefinition {
            label: label.to_string(),
            endnote,
            children: Vec::new(),
            span: Span::NONE,
        });
    }

    fn start_table(&mut self, alignments: Vec<Alignment>, _at: usize) {
        self.open_block(Block::Table {
            alignments,
            rows: Vec::new(),
            span: Span::NONE,
        });
    }

    fn start_table_row(&mut self, _header: bool, span: Span) {
        self.open.push(Open::Row(TableRow {
            cells: Vec::new(),
            span,
        }));
    }

    fn start_table_cell(&mut self, span: Span) {
        self.open.push(Open::Cell(TableCell {
            inlines: Vec::new(),
            span,
        }));
    }

    fn start_quiz_item(&mut self, kind: QuizItemKind, span: Span) {
        self.open_block(Block::QuizItem {
            kind,
            inlines: Vec::new(),
            span,
        });
    }

    fn start_quiz_hint(&mut self, _at: usize) {
        self.open_block(Block::QuizHint {
            children: Vec::new(),
            span: Span::NONE,
        });
    }

    fn start_written_answer(&mut self, _at: usize) {
        self.open_block(Block::WrittenAnswer {
            children: Vec::new(),
            span: Span::NONE,
        });
    }

    fn quiz_answer(&mut self, points: String, content: &str, span: Span) {
        self.block(Block::QuizAnswer {
            points,
            content: content.to_string(),
            span,
        });
    }

    fn code_block(
        &mut self,
        language: Option<String>,
        meta: Option<String>,
        fence: CodeFence,
        content: &str,
        span: Span,
    ) {
        self.block(Block::CodeBlock {
            content: content.to_string(),
            language,
            meta,
            fence,
            span,
        });
    }

    fn html_block(&mut self, content: &str, span: Span) {
        self.block(Block::HtmlBlock {
            content: content.to_string(),
            span,
        });
    }

    fn link_definition(&mut self, label: String, url: String, title: Option<String>, span: Span) {
        self.block(Block::LinkDefinition {
            label,
            url,
            title,
            span,
        });
    }

    fn horizontal_rule(&mut self, marker: char, span: Span) {
        self.block(Block::HorizontalRule { marker, span });
    }

    fn page_break(&mut self, span: Span) {
        self.block(Block::PageBreak { span });
    }

    fn directive(&mut self, keyword: &str, argument: &str, span: Span) {
        self.block(Block::Directive {
            keyword: keyword.to_string(),
            argument: argument.to_string(),
            span,
        });
    }

    fn malformed_braces(&mut self, content: &str, span: Span) {
        self.block(Block::MalformedBraces {
            content: content.to_string(),
            span,
        });
    }

    fn block_attributes(&mut self, attributes: Vec<Attribute>, attached: bool, span: Span) {
        self.block(Block::AttributeList {
            attributes,
            attached,
            span,
        });
    }

    fn settings(&mut self, content: String, span: Span) {
        self.block(Block::Settings { content, span });
    }

    fn text(&mut self, text: Cow<'_, str>, span: Span) {
        self.inline(Inline::Text(text.into_owned(), span));
    }

    fn soft_break(&mut self, span: Span) {
        self.inline(Inline::SoftBreak(span));
    }

    fn line_break(&mut self, backslash: bool, span: Span) {
        self.inline(Inline::LineBreak { backslash, span });
    }

    fn start_style(&mut self, style: Style, span: Span) {
        let children = Vec::new();
        self.open_inline(match style {
            Style::Strong(delimiter) => Inline::Strong {
                delimiter,
                children,
                span,
            },
            Style::Emphasis(delimiter) => Inline::Emphasis {
                delimiter,
                children,
                span,
            },
            Style::Underline => Inline::Underline(children, span),
            Style::Strikethrough => Inline::Strikethrough(children, span),
            Style::Subscript => Inline::Subscript(children, span),
            Style::Superscript => Inline::Superscript(children, span),
        });
    }

    fn start_span(&mut self, span: Span) {
        self.open_inline(Inline::Span(Vec::new(), span));
    }

    fn start_link(&mut self, url: String, title: Option<String>, span: Span) {
        self.open_inline(Inline::Link {
            url,
            title,
            children: Vec::new(),
            span,
        });
    }

    fn start_image(&mut self, url: String, title: Option<String>, span: Span) {
        self.open_inline(Inline::Image {
            url,
            title,
            alt: Vec::new(),
            span,
        });
    }

    fn start_reference(&mut self, label: String, form: ReferenceForm, image: bool, span: Span) {
        self.open_inline(Inline::Reference {
            label,
            form,
            image,
            children: Vec::new(),
            span,
        });
    }

    fn code(&mut self, content: String, span: Span) {
        self.inline(Inline::Code(content, span));
    }

    fn math(&mut self, content: String, format: MathFormat, span: Span) {
        self.inline(Inline::Math {
            content,
            format,
            span,
        });
    }

    fn autolink(&mut self, url: String, email: bool, span: Span) {
        self.inline(Inline::Autolink { url, email, span });
    }

    fn footnote_ref(&mut self, label: String, endnote: bool, span: Span) {
        self.inline(Inline::FootnoteRef {
            label,
            endnote,
            span,
        });
    }

    fn inline_attributes(&mut self, attributes: Vec<Attribute>, span: Span) {
        self.inline(Inline::AttributeList { attributes, span });
    }

    fn emoji(&mut self, name: String, span: Span) {
        self.inline(Inline::Emoji(name, span));
    }

    fn blank(&mut self, length: usize, span: Span) {
        self.inline(Inline::Blank { length, span });
    }

    fn substitution(&mut self, substitution: Substitution, span: Span) {
        self.inline(Inline::Substitution(substitution, span));
    }

    fn html(&mut self, content: String, span: Span) {
        self.inline(Inline::Html(content, span));
    }
}
