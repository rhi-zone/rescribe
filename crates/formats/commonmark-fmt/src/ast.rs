//! AST types for CommonMark documents.
//!
//! Spans are half-open byte ranges into the input and cover the whole
//! construct, delimiters included.

pub use crate::options::*;
pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed CommonMark document.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct CmDoc {
    pub blocks: Vec<Block>,
    /// Link reference definitions in source order, wherever in the document
    /// they appeared. Each is emitted where its span says it was in relation to
    /// the blocks, or after all of them if it has none.
    pub link_defs: Vec<LinkDef>,
    /// Front matter at the very start of the document.
    #[cfg(feature = "frontmatter")]
    pub frontmatter: Option<FrontMatter>,
}

impl CmDoc {
    /// Return a copy of this document with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> CmDoc {
        let mut doc = self.clone();
        clear_spans(doc.blocks.iter_mut().collect(), Vec::new());
        for def in &mut doc.link_defs {
            def.span = Span::NONE;
        }
        #[cfg(feature = "frontmatter")]
        if let Some(fm) = &mut doc.frontmatter {
            fm.span = Span::NONE;
        }
        doc
    }
}

/// The derived drop would recurse once per nesting level, which overflows the
/// stack on input such as a line of 100,000 `>`.
impl Drop for CmDoc {
    fn drop(&mut self) {
        let mut blocks = std::mem::take(&mut self.blocks);
        let mut inlines = Vec::new();
        loop {
            if let Some(block) = blocks.pop() {
                block.into_children(&mut blocks, &mut inlines);
            } else if let Some(inline) = inlines.pop() {
                if let Some(children) = inline.into_children() {
                    inlines.extend(children);
                }
            } else {
                break;
            }
        }
    }
}

/// A front-matter block: raw YAML or TOML text captured verbatim.
#[cfg(feature = "frontmatter")]
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct FrontMatter {
    pub kind: FrontMatterKind,
    /// The lines between the delimiter lines.
    pub content: String,
    pub span: Span,
}

#[cfg(feature = "frontmatter")]
impl FrontMatter {
    pub fn strip_spans(&self) -> FrontMatter {
        FrontMatter {
            span: Span::NONE,
            ..self.clone()
        }
    }
}

/// A block-level node.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    Heading {
        /// 1 to 6.
        level: u8,
        style: HeadingStyle,
        inlines: Vec<Inline>,
        span: Span,
    },
    CodeBlock {
        /// The whole info string, with escapes and entities resolved.
        language: Option<String>,
        /// Ends with a newline unless empty.
        content: String,
        style: CodeBlockStyle,
        span: Span,
    },
    HtmlBlock {
        /// Ends with a newline.
        content: String,
        span: Span,
    },
    Blockquote {
        blocks: Vec<Block>,
        span: Span,
    },
    List {
        kind: ListKind,
        items: Vec<ListItem>,
        /// Items of tight lists hold `Paragraph`s too, though they are rendered
        /// without paragraph tags.
        tight: bool,
        span: Span,
    },
    ThematicBreak {
        marker: ThematicBreakMarker,
        span: Span,
    },
    /// GFM table.
    #[cfg(feature = "tables")]
    Table {
        alignments: Vec<ColumnAlignment>,
        head: TableRow,
        rows: Vec<TableRow>,
        span: Span,
    },
    /// A GFM footnote definition (`[^label]: content`).
    #[cfg(feature = "footnotes")]
    FootnoteDefinition {
        label: String,
        blocks: Vec<Block>,
        span: Span,
    },
    /// A definition list (`term\n:   definition`).
    #[cfg(feature = "definition-lists")]
    DefinitionList {
        items: Vec<DefinitionListItem>,
        /// As for [`Block::List`].
        tight: bool,
        span: Span,
    },
}

/// A header or body row of a [`Block::Table`].
#[cfg(feature = "tables")]
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[cfg(feature = "tables")]
impl TableRow {
    pub fn strip_spans(&self) -> TableRow {
        TableRow {
            cells: self.cells.iter().map(TableCell::strip_spans).collect(),
            span: Span::NONE,
        }
    }
}

/// A table cell. Cells GFM adds to complete a short row have an empty span at
/// the end of that row.
#[cfg(feature = "tables")]
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[cfg(feature = "tables")]
impl TableCell {
    pub fn strip_spans(&self) -> TableCell {
        let mut cell = self.clone();
        clear_spans(Vec::new(), cell.inlines.iter_mut().collect());
        cell.span = Span::NONE;
        cell
    }
}

/// A term and its definitions; a term can have several.
#[cfg(feature = "definition-lists")]
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct DefinitionListItem {
    pub term: Vec<Inline>,
    pub definitions: Vec<Vec<Block>>,
    pub span: Span,
}

#[cfg(feature = "definition-lists")]
impl DefinitionListItem {
    pub fn strip_spans(&self) -> DefinitionListItem {
        let mut item = self.clone();
        clear_spans(
            item.definitions.iter_mut().flatten().collect(),
            item.term.iter_mut().collect(),
        );
        item.span = Span::NONE;
        item
    }
}

/// An item of a [`Block::List`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct ListItem {
    pub blocks: Vec<Block>,
    pub span: Span,
    /// The item's own number in an ordered list. `None` counts up from the
    /// list's start. The first item's value has no effect: that is the start.
    pub number: Option<ItemNumber>,
    /// GFM task-list checkbox state; `None` for ordinary items.
    #[cfg(feature = "task-lists")]
    pub checked: Option<bool>,
}

impl ListItem {
    /// Return a copy with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> ListItem {
        let mut item = self.clone();
        clear_spans(item.blocks.iter_mut().collect(), Vec::new());
        item.span = Span::NONE;
        item
    }
}

/// An inline node.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum Inline {
    Text {
        content: String,
        span: Span,
    },
    SoftBreak {
        span: Span,
    },
    HardBreak {
        style: HardBreakStyle,
        span: Span,
    },
    Emphasis {
        marker: EmphasisMarker,
        inlines: Vec<Inline>,
        span: Span,
    },
    Strong {
        marker: EmphasisMarker,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// GFM strikethrough.
    #[cfg(feature = "strikethrough")]
    Strikethrough {
        marker: StrikethroughMarker,
        inlines: Vec<Inline>,
        span: Span,
    },
    Code {
        content: String,
        span: Span,
    },
    HtmlInline {
        content: String,
        span: Span,
    },
    Link {
        inlines: Vec<Inline>,
        url: String,
        title: Option<String>,
        kind: LinkKind,
        span: Span,
    },
    Image {
        /// The image description. Alt text is its [`plain_text`].
        inlines: Vec<Inline>,
        url: String,
        title: Option<String>,
        kind: LinkKind,
        span: Span,
    },
    /// A reference to a footnote definition (`[^label]`).
    #[cfg(feature = "footnotes")]
    FootnoteReference {
        label: String,
        span: Span,
    },
    /// Inline math (`$math$`); `source` is verbatim.
    #[cfg(feature = "math")]
    InlineMath {
        source: String,
        span: Span,
    },
    /// Display math (`$$math$$`); `source` is verbatim. An inline because it
    /// can appear in the middle of a paragraph.
    #[cfg(feature = "math")]
    DisplayMath {
        source: String,
        span: Span,
    },
}

/// The text of `inlines` without markup, as used for an image's alt text. Line
/// breaks become spaces; raw HTML and footnote references are left out.
pub fn plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    let mut stack = vec![inlines.iter()];
    while let Some(iter) = stack.last_mut() {
        let Some(inline) = iter.next() else {
            stack.pop();
            continue;
        };
        match inline {
            Inline::Text { content, .. } | Inline::Code { content, .. } => out.push_str(content),
            Inline::SoftBreak { .. } | Inline::HardBreak { .. } => out.push(' '),
            Inline::Emphasis { inlines, .. }
            | Inline::Strong { inlines, .. }
            | Inline::Link { inlines, .. }
            | Inline::Image { inlines, .. } => stack.push(inlines.iter()),
            #[cfg(feature = "strikethrough")]
            Inline::Strikethrough { inlines, .. } => stack.push(inlines.iter()),
            Inline::HtmlInline { .. } => {}
            #[cfg(feature = "footnotes")]
            Inline::FootnoteReference { .. } => {}
            #[cfg(feature = "math")]
            Inline::InlineMath { source, .. } | Inline::DisplayMath { source, .. } => {
                out.push_str(source)
            }
        }
    }
    out
}

impl Block {
    #[cfg(feature = "writer-builder")]
    pub(crate) fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::HtmlBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::List { span, .. }
            | Block::ThematicBreak { span, .. } => *span,
            #[cfg(feature = "tables")]
            Block::Table { span, .. } => *span,
            #[cfg(feature = "footnotes")]
            Block::FootnoteDefinition { span, .. } => *span,
            #[cfg(feature = "definition-lists")]
            Block::DefinitionList { span, .. } => *span,
        }
    }

    /// Return a copy with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> Block {
        let mut block = self.clone();
        clear_spans(vec![&mut block], Vec::new());
        block
    }

    fn into_children(self, blocks: &mut Vec<Block>, inlines: &mut Vec<Inline>) {
        match self {
            Block::Paragraph { inlines: c, .. } | Block::Heading { inlines: c, .. } => {
                inlines.extend(c)
            }
            Block::Blockquote { blocks: c, .. } => blocks.extend(c),
            Block::List { items, .. } => blocks.extend(items.into_iter().flat_map(|i| i.blocks)),
            Block::CodeBlock { .. } | Block::HtmlBlock { .. } | Block::ThematicBreak { .. } => {}
            #[cfg(feature = "tables")]
            Block::Table { head, rows, .. } => {
                for row in std::iter::once(head).chain(rows) {
                    inlines.extend(row.cells.into_iter().flat_map(|c| c.inlines));
                }
            }
            #[cfg(feature = "footnotes")]
            Block::FootnoteDefinition { blocks: c, .. } => blocks.extend(c),
            #[cfg(feature = "definition-lists")]
            Block::DefinitionList { items, .. } => {
                for item in items {
                    inlines.extend(item.term);
                    blocks.extend(item.definitions.into_iter().flatten());
                }
            }
        }
    }
}

impl Inline {
    /// Return a copy with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> Inline {
        let mut inline = self.clone();
        clear_spans(Vec::new(), vec![&mut inline]);
        inline
    }

    fn into_children(self) -> Option<Vec<Inline>> {
        match self {
            Inline::Emphasis { inlines, .. }
            | Inline::Strong { inlines, .. }
            | Inline::Link { inlines, .. }
            | Inline::Image { inlines, .. } => Some(inlines),
            #[cfg(feature = "strikethrough")]
            Inline::Strikethrough { inlines, .. } => Some(inlines),
            _ => None,
        }
    }
}

fn clear_spans<'a>(mut blocks: Vec<&'a mut Block>, mut inlines: Vec<&'a mut Inline>) {
    while let Some(block) = blocks.pop() {
        match block {
            Block::Paragraph { inlines: c, span }
            | Block::Heading {
                inlines: c, span, ..
            } => {
                *span = Span::NONE;
                inlines.extend(c);
            }
            Block::Blockquote { blocks: c, span } => {
                *span = Span::NONE;
                blocks.extend(c);
            }
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    blocks.extend(&mut item.blocks);
                }
            }
            Block::CodeBlock { span, .. }
            | Block::HtmlBlock { span, .. }
            | Block::ThematicBreak { span, .. } => *span = Span::NONE,
            #[cfg(feature = "tables")]
            Block::Table {
                head, rows, span, ..
            } => {
                *span = Span::NONE;
                for row in std::iter::once(head).chain(rows) {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        inlines.extend(&mut cell.inlines);
                    }
                }
            }
            #[cfg(feature = "footnotes")]
            Block::FootnoteDefinition {
                blocks: c, span, ..
            } => {
                *span = Span::NONE;
                blocks.extend(c);
            }
            #[cfg(feature = "definition-lists")]
            Block::DefinitionList { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    inlines.extend(&mut item.term);
                    blocks.extend(item.definitions.iter_mut().flatten());
                }
            }
        }
    }
    while let Some(inline) = inlines.pop() {
        match inline {
            Inline::Emphasis {
                inlines: c, span, ..
            }
            | Inline::Strong {
                inlines: c, span, ..
            }
            | Inline::Link {
                inlines: c, span, ..
            }
            | Inline::Image {
                inlines: c, span, ..
            } => {
                *span = Span::NONE;
                inlines.extend(c);
            }
            #[cfg(feature = "strikethrough")]
            Inline::Strikethrough {
                inlines: c, span, ..
            } => {
                *span = Span::NONE;
                inlines.extend(c);
            }
            Inline::Text { span, .. }
            | Inline::SoftBreak { span }
            | Inline::HardBreak { span, .. }
            | Inline::Code { span, .. }
            | Inline::HtmlInline { span, .. } => *span = Span::NONE,
            #[cfg(feature = "footnotes")]
            Inline::FootnoteReference { span, .. } => *span = Span::NONE,
            #[cfg(feature = "math")]
            Inline::InlineMath { span, .. } | Inline::DisplayMath { span, .. } => {
                *span = Span::NONE
            }
        }
    }
}
