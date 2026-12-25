//! XWiki AST.
//!
//! The tree follows the event model of the reference parser
//! (`xwiki-rendering`, syntax `xwiki/2.1`). Spans are byte ranges into the
//! input and cover the whole construct, delimiters included.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// Decoded `key="value"` pairs, in source order. A key written without a value
/// has an empty value.
pub type Params = Vec<(String, String)>;

/// A parsed XWiki document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct XwikiDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl XwikiDoc {
    /// Reset every span to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        clear_spans(Work::Blocks(&mut self.blocks));
        self
    }
}

/// Block-level element.
///
/// Dropping a `Block` is iterative, so arbitrarily deep trees are safe to drop;
/// as a consequence fields can't be moved out by pattern (use `std::mem::take`).
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading {
        /// 1 to 6.
        level: u8,
        inlines: Vec<Inline>,
        params: Params,
        span: Span,
    },
    /// A paragraph. Directly inside a [`ListItem`] or [`DefinitionItem`] it is a
    /// bare run of inline content; inside a [`Block::Blockquote`] it is one
    /// quotation line.
    Paragraph {
        inlines: Vec<Inline>,
        params: Params,
        span: Span,
    },
    /// The `{{code}}` macro.
    CodeBlock {
        content: String,
        /// The `language` parameter.
        language: Option<String>,
        /// All other parameters.
        params: Params,
        /// False when the input ended before `{{/code}}`.
        closed: bool,
        span: Span,
    },
    /// `{{{ ... }}}` standing on its own.
    VerbatimBlock {
        content: String,
        params: Params,
        /// False when the input ended before `}}}`.
        closed: bool,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        params: Params,
        span: Span,
    },
    List {
        ordered: bool,
        items: Vec<ListItem>,
        params: Params,
        span: Span,
    },
    /// `; term` / `: description` lines.
    DefinitionList {
        items: Vec<DefinitionItem>,
        params: Params,
        span: Span,
    },
    HorizontalRule {
        params: Params,
        span: Span,
    },
    /// `>` quotation. Children are `Paragraph`s (one per line) and nested
    /// `Blockquote`s.
    Blockquote {
        children: Vec<Block>,
        params: Params,
        span: Span,
    },
    /// `((( ... )))`.
    Group {
        blocks: Vec<Block>,
        params: Params,
        span: Span,
    },
    /// A macro standing on its own. Which content a macro takes, and whether it
    /// is wiki syntax, is up to the macro, so it is kept verbatim.
    MacroBlock {
        name: String,
        /// Source text between the name and `}}`; see [`crate::parse_params`].
        params: String,
        /// `None` for `{{name/}}`.
        content: Option<String>,
        /// False when the input ended before `{{/name}}`.
        closed: bool,
        span: Span,
    },
    /// Blank lines beyond the ones that separate blocks; XWiki renders them.
    EmptyLines {
        count: usize,
        span: Span,
    },
}

/// Item of a [`Block::List`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListItem {
    /// `Paragraph`s and `Group`s, then nested lists.
    pub blocks: Vec<Block>,
    pub params: Params,
    pub span: Span,
}

/// Item of a [`Block::DefinitionList`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionItem {
    /// True for `;`, false for `:`.
    pub is_term: bool,
    pub blocks: Vec<Block>,
    pub params: Params,
    pub span: Span,
}

/// A table row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub params: Params,
    pub span: Span,
}

/// A table cell.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableCell {
    pub is_header: bool,
    /// Written `!!` / `!=` rather than `|` / `|=`.
    pub bang: bool,
    pub inlines: Vec<Inline>,
    pub params: Params,
    pub span: Span,
}

/// Inline element. Dropping is iterative, as for [`Block`].
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    Underline(Vec<Inline>, Span),
    Strikeout(Vec<Inline>, Span),
    Superscript(Vec<Inline>, Span),
    Subscript(Vec<Inline>, Span),
    /// `##text##`; unlike [`Inline::Verbatim`], the content is markup.
    Monospace(Vec<Inline>, Span),
    /// `(% params %)text(%%)`.
    Format {
        params: Params,
        children: Vec<Inline>,
        span: Span,
    },
    /// `{{{text}}}`.
    Verbatim {
        content: String,
        /// False when the input ended before `}}}`.
        closed: bool,
        span: Span,
    },
    Link {
        url: String,
        /// Empty for `[[url]]` and for freestanding links.
        label: Vec<Inline>,
        params: Params,
        /// Written without brackets.
        freestanding: bool,
        span: Span,
    },
    Image {
        url: String,
        /// The `alt` parameter.
        alt: Option<String>,
        /// All other parameters.
        params: Params,
        /// Written without brackets.
        freestanding: bool,
        span: Span,
    },
    /// `[[caption>>image:url]]`.
    CaptionedImage {
        url: String,
        alt: Option<String>,
        params: Params,
        caption: Vec<Block>,
        span: Span,
    },
    /// Like [`Block::MacroBlock`], within a line.
    Macro {
        name: String,
        params: String,
        content: Option<String>,
        closed: bool,
        span: Span,
    },
    /// `((( ... )))` within a table cell or heading. Not used elsewhere: groups
    /// are [`Block::Group`] in every context that holds blocks.
    Group {
        blocks: Vec<Block>,
        params: Params,
        span: Span,
    },
    LineBreak {
        span: Span,
    },
    SoftBreak {
        span: Span,
    },
}

impl Block {
    /// Reset every span to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        clear_spans(Work::Blocks(std::slice::from_mut(&mut self)));
        self
    }
}

impl Inline {
    /// Reset every span to [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        clear_spans(Work::Inlines(std::slice::from_mut(&mut self)));
        self
    }
}

enum Work<'a> {
    Blocks(&'a mut [Block]),
    Inlines(&'a mut [Inline]),
}

fn clear_spans(root: Work<'_>) {
    let mut work = vec![root];
    while let Some(w) = work.pop() {
        match w {
            Work::Blocks(blocks) => {
                for block in blocks {
                    match block {
                        Block::Heading { inlines, span, .. }
                        | Block::Paragraph { inlines, span, .. } => {
                            *span = Span::NONE;
                            work.push(Work::Inlines(inlines));
                        }
                        Block::Table { rows, span, .. } => {
                            *span = Span::NONE;
                            for row in rows {
                                row.span = Span::NONE;
                                for cell in &mut row.cells {
                                    cell.span = Span::NONE;
                                    work.push(Work::Inlines(&mut cell.inlines));
                                }
                            }
                        }
                        Block::List { items, span, .. } => {
                            *span = Span::NONE;
                            for item in items {
                                item.span = Span::NONE;
                                work.push(Work::Blocks(&mut item.blocks));
                            }
                        }
                        Block::DefinitionList { items, span, .. } => {
                            *span = Span::NONE;
                            for item in items {
                                item.span = Span::NONE;
                                work.push(Work::Blocks(&mut item.blocks));
                            }
                        }
                        Block::Blockquote {
                            children: blocks,
                            span,
                            ..
                        }
                        | Block::Group { blocks, span, .. } => {
                            *span = Span::NONE;
                            work.push(Work::Blocks(blocks));
                        }
                        Block::CodeBlock { span, .. }
                        | Block::VerbatimBlock { span, .. }
                        | Block::HorizontalRule { span, .. }
                        | Block::MacroBlock { span, .. }
                        | Block::EmptyLines { span, .. } => *span = Span::NONE,
                    }
                }
            }
            Work::Inlines(inlines) => {
                for inline in inlines {
                    match inline {
                        Inline::Bold(children, span)
                        | Inline::Italic(children, span)
                        | Inline::Underline(children, span)
                        | Inline::Strikeout(children, span)
                        | Inline::Superscript(children, span)
                        | Inline::Subscript(children, span)
                        | Inline::Monospace(children, span)
                        | Inline::Format { children, span, .. }
                        | Inline::Link {
                            label: children,
                            span,
                            ..
                        } => {
                            *span = Span::NONE;
                            work.push(Work::Inlines(children));
                        }
                        Inline::CaptionedImage {
                            caption: blocks,
                            span,
                            ..
                        }
                        | Inline::Group { blocks, span, .. } => {
                            *span = Span::NONE;
                            work.push(Work::Blocks(blocks));
                        }
                        Inline::Text(_, span)
                        | Inline::Verbatim { span, .. }
                        | Inline::Image { span, .. }
                        | Inline::Macro { span, .. }
                        | Inline::LineBreak { span }
                        | Inline::SoftBreak { span } => *span = Span::NONE,
                    }
                }
            }
        }
    }
}

/// Descendants detached from their parents, so that dropping never recurses.
#[derive(Default)]
struct Detached {
    blocks: Vec<Block>,
    inlines: Vec<Inline>,
}

impl Detached {
    fn take_block(&mut self, block: &mut Block) {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph { inlines, .. } => {
                self.inlines.append(inlines);
            }
            Block::Table { rows, .. } => {
                for cell in rows.iter_mut().flat_map(|row| &mut row.cells) {
                    self.inlines.append(&mut cell.inlines);
                }
            }
            Block::List { items, .. } => {
                for item in items {
                    self.blocks.append(&mut item.blocks);
                }
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    self.blocks.append(&mut item.blocks);
                }
            }
            Block::Blockquote {
                children: blocks, ..
            }
            | Block::Group { blocks, .. } => self.blocks.append(blocks),
            Block::CodeBlock { .. }
            | Block::VerbatimBlock { .. }
            | Block::HorizontalRule { .. }
            | Block::MacroBlock { .. }
            | Block::EmptyLines { .. } => {}
        }
    }

    fn take_inline(&mut self, inline: &mut Inline) {
        match inline {
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Underline(children, _)
            | Inline::Strikeout(children, _)
            | Inline::Superscript(children, _)
            | Inline::Subscript(children, _)
            | Inline::Monospace(children, _)
            | Inline::Format { children, .. }
            | Inline::Link {
                label: children, ..
            } => self.inlines.append(children),
            Inline::CaptionedImage {
                caption: blocks, ..
            }
            | Inline::Group { blocks, .. } => self.blocks.append(blocks),
            Inline::Text(..)
            | Inline::Verbatim { .. }
            | Inline::Image { .. }
            | Inline::Macro { .. }
            | Inline::LineBreak { .. }
            | Inline::SoftBreak { .. } => {}
        }
    }

    fn drain(mut self) {
        loop {
            if let Some(mut block) = self.blocks.pop() {
                self.take_block(&mut block);
            } else if let Some(mut inline) = self.inlines.pop() {
                self.take_inline(&mut inline);
            } else {
                break;
            }
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        let mut detached = Detached::default();
        detached.take_block(self);
        detached.drain();
    }
}

impl Drop for Inline {
    fn drop(&mut self) {
        let mut detached = Detached::default();
        detached.take_inline(self);
        detached.drain();
    }
}
