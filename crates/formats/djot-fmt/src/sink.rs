//! The interface between the parser and what it builds.
//!
//! The block and inline parsers call a [`Sink`] as they recognize constructs.
//! `parse()` plugs in [`TreeSink`], which assembles AST nodes directly;
//! `events()` and `StreamingParser` plug in [`EventSink`](crate::events::EventSink).

use crate::ast::*;
use crate::block::{numeral_letter, start_of};
use std::borrow::Cow;

/// A construct that contains others.
#[derive(Debug)]
pub(crate) enum Open {
    Paragraph,
    Heading(u8),
    Blockquote,
    List(ListKind),
    Item {
        checked: Option<bool>,
        number: Option<u32>,
    },
    DefList,
    DefItem,
    Term,
    Desc,
    Div {
        class: Option<String>,
        colons: usize,
    },
    Code {
        language: Option<String>,
        fence: Fence,
    },
    Raw {
        format: String,
        fence: Fence,
    },
    Footnote(String),
    Table(Vec<Alignment>),
    Caption,
    Row(Option<Vec<Alignment>>),
    Cell(Alignment),
    Delimited {
        kind: Delimited,
        braced: bool,
    },
    Link(LinkTarget),
    Image(LinkTarget),
    Span {
        bare: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Delimited {
    Emphasis,
    Strong,
    Delete,
    Insert,
    Highlight,
    Subscript,
    Superscript,
    Quoted(QuoteKind),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Close {
    Paragraph,
    Heading,
    Blockquote,
    List { tight: bool },
    Item,
    DefList,
    DefItem,
    Term,
    Desc,
    Div,
    Code,
    Raw,
    Footnote,
    Table,
    Caption,
    Row,
    Cell,
    Delimited(Delimited),
    Link,
    Image,
    Span,
}

#[derive(Debug)]
pub(crate) enum Leaf<'s> {
    ThematicBreak(ThematicMarker),
    LinkDef {
        label: String,
        url: String,
    },
    BlockAttributes,
    /// One line of a code or raw block, with its line ending.
    CodeLine(Cow<'s, str>),
    RawLine(Cow<'s, str>),
    Text(Cow<'s, str>),
    SoftBreak,
    HardBreak,
    NonBreakingSpace,
    SmartPunct(SmartPunct, bool),
    Verbatim(Cow<'s, str>),
    MathInline(Cow<'s, str>),
    MathDisplay(Cow<'s, str>),
    RawInline {
        format: String,
        content: Cow<'s, str>,
    },
    FootnoteRef(String),
    Symbol(String),
    Autolink {
        url: String,
        is_email: bool,
    },
    InlineAttributes,
}

pub(crate) trait Sink<'s> {
    fn open(&mut self, node: Open, attr: Attr, start: usize);
    fn close(&mut self, node: Close, end: usize);
    fn leaf(&mut self, leaf: Leaf<'s>, attr: Attr, span: Span);
    /// A blank line that makes the enclosing list loose.
    fn blank_line(&mut self);
    /// The open list's kind turned out not to be the one it was opened with.
    fn list_kind(&mut self, kind: ListKind);
    fn diagnostic(&mut self, diagnostic: Diagnostic);
}

struct Frame {
    open: Open,
    attr: Attr,
    start: usize,
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
    items: Vec<ListItem>,
    def_items: Vec<DefItem>,
    rows: Vec<TableRow>,
    cells: Vec<TableCell>,
    text: String,
    caption: Option<Vec<Inline>>,
    term_attr: Attr,
    blank_before: bool,
    blank_lines: Vec<usize>,
}

impl Frame {
    fn new(open: Open, attr: Attr, start: usize) -> Self {
        Frame {
            open,
            attr,
            start,
            blocks: Vec::new(),
            inlines: Vec::new(),
            items: Vec::new(),
            def_items: Vec::new(),
            rows: Vec::new(),
            cells: Vec::new(),
            text: String::new(),
            caption: None,
            term_attr: Attr::default(),
            blank_before: false,
            blank_lines: Vec::new(),
        }
    }
}

/// Builds the AST.
#[derive(Default)]
pub(crate) struct TreeSink {
    stack: Vec<Frame>,
    blocks: Vec<Block>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl TreeSink {
    pub(crate) fn finish(self) -> (DjotDoc, Vec<Diagnostic>) {
        (
            DjotDoc {
                blocks: self.blocks,
            },
            self.diagnostics,
        )
    }

    fn push_block(&mut self, block: Block) {
        match self.stack.last_mut() {
            Some(frame) => frame.blocks.push(block),
            None => self.blocks.push(block),
        }
    }

    fn push_inline(&mut self, inline: Inline) {
        if let Some(frame) = self.stack.last_mut() {
            frame.inlines.push(inline);
        }
    }
}

impl<'s> Sink<'s> for TreeSink {
    fn open(&mut self, node: Open, attr: Attr, start: usize) {
        let mut frame = Frame::new(node, attr, start);
        if matches!(frame.open, Open::Item { .. })
            && let Some(list) = self.stack.last_mut()
        {
            frame.blank_before = std::mem::take(&mut list.blank_before);
        }
        self.stack.push(frame);
    }

    fn close(&mut self, node: Close, end: usize) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let Frame {
            open,
            attr,
            start,
            blocks,
            inlines,
            items,
            def_items,
            rows,
            cells,
            text,
            caption,
            term_attr,
            blank_before,
            blank_lines,
        } = frame;
        let span = Span::new(start, end.max(start));
        let block = match open {
            Open::Paragraph => Block::Paragraph {
                inlines,
                attr,
                span,
            },
            Open::Heading(level) => Block::Heading {
                level,
                inlines,
                attr,
                span,
            },
            Open::Blockquote => Block::Blockquote { blocks, attr, span },
            Open::List(kind) => Block::List {
                kind,
                items,
                tight: matches!(node, Close::List { tight: true }),
                attr,
                span,
            },
            Open::DefList => Block::DefinitionList {
                items: def_items,
                attr,
                span,
            },
            Open::Div { class, colons } => Block::Div {
                class,
                colons,
                blocks,
                attr,
                span,
            },
            Open::Code { language, fence } => Block::CodeBlock {
                language,
                content: text,
                fence,
                attr,
                span,
            },
            Open::Raw { format, fence } => Block::RawBlock {
                format,
                content: text,
                fence,
                attr,
                span,
            },
            Open::Footnote(label) => Block::FootnoteDef(FootnoteDef {
                label,
                blocks,
                attr,
                span,
            }),
            Open::Table(alignments) => Block::Table {
                caption,
                alignments,
                rows,
                attr,
                span,
            },
            Open::Item { checked, number } => {
                if let Some(list) = self.stack.last_mut() {
                    list.items.push(ListItem {
                        blocks,
                        checked,
                        number,
                        blank_before,
                        blank_lines,
                        span,
                    });
                }
                return;
            }
            Open::DefItem => {
                if let Some(list) = self.stack.last_mut() {
                    list.def_items.push(DefItem {
                        term: inlines,
                        term_attr,
                        definitions: blocks,
                        span,
                    });
                }
                return;
            }
            Open::Term => {
                if let Some(item) = self.stack.last_mut() {
                    item.inlines = inlines;
                    item.term_attr = attr;
                }
                return;
            }
            Open::Desc => {
                if let Some(item) = self.stack.last_mut() {
                    item.blocks = blocks;
                }
                return;
            }
            Open::Caption => {
                if let Some(table) = self.stack.last_mut() {
                    table.caption = Some(inlines);
                }
                return;
            }
            Open::Row(separator) => {
                if let Some(table) = self.stack.last_mut() {
                    table.rows.push(TableRow {
                        cells,
                        separator,
                        span,
                    });
                }
                return;
            }
            Open::Cell(alignment) => {
                if let Some(row) = self.stack.last_mut() {
                    row.cells.push(TableCell {
                        inlines,
                        alignment,
                        span,
                    });
                }
                return;
            }
            Open::Delimited { kind, braced } => {
                self.push_inline(match kind {
                    Delimited::Emphasis => Inline::Emphasis {
                        inlines,
                        braced,
                        attr,
                        span,
                    },
                    Delimited::Strong => Inline::Strong {
                        inlines,
                        braced,
                        attr,
                        span,
                    },
                    Delimited::Subscript => Inline::Subscript {
                        inlines,
                        braced,
                        attr,
                        span,
                    },
                    Delimited::Superscript => Inline::Superscript {
                        inlines,
                        braced,
                        attr,
                        span,
                    },
                    Delimited::Quoted(kind) => Inline::Quoted {
                        kind,
                        inlines,
                        braced,
                        attr,
                        span,
                    },
                    Delimited::Delete => Inline::Delete {
                        inlines,
                        attr,
                        span,
                    },
                    Delimited::Insert => Inline::Insert {
                        inlines,
                        attr,
                        span,
                    },
                    Delimited::Highlight => Inline::Highlight {
                        inlines,
                        attr,
                        span,
                    },
                });
                return;
            }
            Open::Link(target) => {
                self.push_inline(Inline::Link {
                    inlines,
                    target,
                    attr,
                    span,
                });
                return;
            }
            Open::Image(target) => {
                self.push_inline(Inline::Image {
                    inlines,
                    target,
                    attr,
                    span,
                });
                return;
            }
            Open::Span { bare } => {
                self.push_inline(Inline::Span {
                    inlines,
                    bare,
                    attr,
                    span,
                });
                return;
            }
        };
        self.push_block(block);
    }

    fn leaf(&mut self, leaf: Leaf<'s>, attr: Attr, span: Span) {
        let inline = match leaf {
            Leaf::ThematicBreak(marker) => {
                return self.push_block(Block::ThematicBreak { marker, attr, span });
            }
            Leaf::LinkDef { label, url } => {
                return self.push_block(Block::LinkDef(LinkDef {
                    label,
                    url,
                    attr,
                    span,
                }));
            }
            Leaf::BlockAttributes => return self.push_block(Block::Attributes { attr, span }),
            Leaf::CodeLine(line) | Leaf::RawLine(line) => {
                if let Some(frame) = self.stack.last_mut() {
                    frame.text.push_str(&line);
                }
                return;
            }
            Leaf::Text(content) => Inline::Text {
                content: content.into_owned(),
                span,
            },
            Leaf::SoftBreak => Inline::SoftBreak { span },
            Leaf::HardBreak => Inline::HardBreak { span },
            Leaf::NonBreakingSpace => Inline::NonBreakingSpace { span },
            Leaf::SmartPunct(kind, braced) => Inline::SmartPunct { kind, braced, span },
            Leaf::Verbatim(content) => Inline::Verbatim {
                content: content.into_owned(),
                attr,
                span,
            },
            Leaf::MathInline(content) => Inline::MathInline {
                content: content.into_owned(),
                attr,
                span,
            },
            Leaf::MathDisplay(content) => Inline::MathDisplay {
                content: content.into_owned(),
                attr,
                span,
            },
            Leaf::RawInline { format, content } => Inline::RawInline {
                format,
                content: content.into_owned(),
                attr,
                span,
            },
            Leaf::FootnoteRef(label) => Inline::FootnoteRef { label, attr, span },
            Leaf::Symbol(name) => Inline::Symbol { name, attr, span },
            Leaf::Autolink { url, is_email } => Inline::Autolink {
                url,
                is_email,
                attr,
                span,
            },
            Leaf::InlineAttributes => Inline::Attributes { attr, span },
        };
        self.push_inline(inline);
    }

    fn blank_line(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            match frame.open {
                Open::List(_) => frame.blank_before = true,
                _ => frame.blank_lines.push(frame.blocks.len()),
            }
        }
    }

    fn list_kind(&mut self, kind: ListKind) {
        if let Some(frame) = self.stack.last_mut() {
            if let Open::List(old) = &frame.open {
                let next = start_of(&kind).zip(start_of(old));
                for (index, item) in (0..).zip(&mut frame.items) {
                    let Some((start, old_start)) = next else {
                        break;
                    };
                    // The only change of kind is from roman numerals to letters.
                    let number = item.number.unwrap_or(old_start.saturating_add(index));
                    item.number = numeral_letter(number).filter(|&n| n != start + index);
                }
            }
            frame.open = Open::List(kind);
        }
    }

    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}
