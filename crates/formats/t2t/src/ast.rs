//! txt2tags AST types.
//!
//! Text fields hold source text: txt2tags has no escape sequences, so nothing is decoded.

pub use rescribe_format_api::Span;
pub use rescribe_format_api::{Diagnostic, Severity};

/// A parsed txt2tags document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct T2tDoc {
    pub blocks: Vec<Block>,
    /// Line 1 of the header area. When it is `None` the document has empty headers, and `author`
    /// and `date` cannot be expressed in txt2tags.
    pub title: Option<String>,
    /// Line 2 of the header area.
    pub author: Option<String>,
    /// Line 3 of the header area.
    pub date: Option<String>,
    /// The header lines, or `None` when there is no header.
    pub header_span: Option<Span>,
    pub span: Span,
}

impl T2tDoc {
    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        T2tDoc {
            blocks: strip_blocks(&self.blocks),
            title: self.title.clone(),
            author: self.author.clone(),
            date: self.date.clone(),
            header_span: None,
            span: Span::NONE,
        }
    }
}

fn strip_blocks(blocks: &[Block]) -> Vec<Block> {
    blocks.iter().map(Block::strip_spans).collect()
}

fn strip_inlines(inlines: &[Inline]) -> Vec<Inline> {
    inlines.iter().map(Inline::strip_spans).collect()
}

/// How a comment is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommentKind {
    /// `%text`
    Line,
    /// Lines between two `%%%` lines.
    Area,
    /// `%!keyword: value`, a setting or command. The content starts after the `%!`.
    Setting,
}

/// Horizontal alignment of a table cell, given by the spaces around its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CellAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `= Title =` or `+ Numbered title +`. Titles have no inline markup, so the parser produces at
    /// most one [`Inline::Text`] here.
    Heading {
        level: u8,
        numbered: bool,
        /// Anchor name: `= Title =[label]`.
        label: Option<String>,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Verbatim text, marked with ` ``` `.
    CodeBlock {
        /// Lines joined with `\n`, without a final newline.
        content: String,
        /// Written as ` ``` text` instead of an area between two marks.
        one_line: bool,
        span: Span,
    },
    /// Text in which marks are not interpreted, marked with `"""`. Unlike [`Block::TaggedBlock`] it
    /// is ordinary text, escaped for the output format.
    RawBlock {
        content: String,
        one_line: bool,
        span: Span,
    },
    /// Code in the output format, passed through untouched, marked with `'''`.
    TaggedBlock {
        content: String,
        one_line: bool,
        span: Span,
    },
    /// One quote level (one TAB).
    Blockquote {
        children: Vec<Block>,
        span: Span,
    },
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        /// The first row starts with a space, which centers the table.
        centered: bool,
        span: Span,
    },
    HorizontalRule {
        /// The 20 or more `-`, `=` and `_` characters. A leading `=` means a strong line.
        marks: String,
        span: Span,
    },
    DefinitionList {
        items: Vec<(Vec<Inline>, Vec<Block>)>,
        span: Span,
    },
    Comment {
        content: String,
        kind: CommentKind,
        span: Span,
    },
}

impl Block {
    /// Return a copy of this block with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut block = match self {
            Block::Paragraph { inlines, .. } => Block::Paragraph {
                inlines: strip_inlines(inlines),
                span: Span::NONE,
            },
            Block::Heading {
                level,
                numbered,
                label,
                inlines,
                ..
            } => Block::Heading {
                level: *level,
                numbered: *numbered,
                label: label.clone(),
                inlines: strip_inlines(inlines),
                span: Span::NONE,
            },
            Block::Blockquote { children, .. } => Block::Blockquote {
                children: strip_blocks(children),
                span: Span::NONE,
            },
            Block::List { ordered, items, .. } => Block::List {
                ordered: *ordered,
                items: items.iter().map(|item| strip_blocks(item)).collect(),
                span: Span::NONE,
            },
            Block::Table { rows, centered, .. } => Block::Table {
                rows: rows.iter().map(TableRow::strip_spans).collect(),
                centered: *centered,
                span: Span::NONE,
            },
            Block::DefinitionList { items, .. } => Block::DefinitionList {
                items: items
                    .iter()
                    .map(|(term, desc)| (strip_inlines(term), strip_blocks(desc)))
                    .collect(),
                span: Span::NONE,
            },
            Block::CodeBlock { .. }
            | Block::RawBlock { .. }
            | Block::TaggedBlock { .. }
            | Block::HorizontalRule { .. }
            | Block::Comment { .. } => self.clone(),
        };
        if let Block::CodeBlock { span, .. }
        | Block::RawBlock { span, .. }
        | Block::TaggedBlock { span, .. }
        | Block::HorizontalRule { span, .. }
        | Block::Comment { span, .. } = &mut block
        {
            *span = Span::NONE;
        }
        block
    }
}

/// A table row.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    /// The row starts with `||`.
    pub is_header: bool,
    /// The row ends with a pipe, which gives the table a border.
    pub border: bool,
    /// Comments between this row and the next one; they don't end the table.
    pub comments: Vec<TableComment>,
    pub span: Span,
}

impl TableRow {
    pub fn strip_spans(&self) -> Self {
        TableRow {
            cells: self
                .cells
                .iter()
                .map(|cell| TableCell {
                    inlines: strip_inlines(&cell.inlines),
                    span: Span::NONE,
                    ..*cell
                })
                .collect(),
            is_header: self.is_header,
            border: self.border,
            comments: self
                .comments
                .iter()
                .map(|c| TableComment {
                    content: c.content.clone(),
                    kind: c.kind,
                    span: Span::NONE,
                })
                .collect(),
            span: Span::NONE,
        }
    }
}

/// A table cell.
#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub align: CellAlign,
    /// Number of columns covered: the number of pipes that close the cell.
    pub colspan: usize,
    pub span: Span,
}

/// A comment inside a table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableComment {
    pub content: String,
    pub kind: CommentKind,
    pub span: Span,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    Underline(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    Code(String, Span),
    Link {
        /// The address as written, without the protocol that txt2tags adds to `www.` and `ftp.`
        /// addresses and to e-mail addresses.
        url: String,
        children: Vec<Inline>,
        /// Written as a plain address instead of `[label address]`.
        bare: bool,
        span: Span,
    },
    Image {
        url: String,
        span: Span,
    },
    /// txt2tags has no line break mark: the parser never produces this, and it is written as a
    /// [`Inline::SoftBreak`].
    LineBreak(Span),
    /// A line end inside a paragraph.
    SoftBreak(Span),
    /// `""text""`: text in which marks are not interpreted.
    Verbatim(String, Span),
    /// `''text''`: code in the output format, passed through untouched.
    Tagged(String, Span),
    /// `%%name` or `%%name(format)`, without the `%%`. `toc` is only recognized alone on a line.
    Macro(String, Span),
    /// A comment on its own line(s) between two lines of a paragraph.
    Comment {
        content: String,
        kind: CommentKind,
        span: Span,
    },
    /// A `"""` area between two lines of a paragraph, like [`Block::RawBlock`].
    RawArea {
        content: String,
        one_line: bool,
        span: Span,
    },
    /// A `'''` area between two lines of a paragraph, like [`Block::TaggedBlock`].
    TaggedArea {
        content: String,
        one_line: bool,
        span: Span,
    },
}

impl Inline {
    /// Return a copy of this inline with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        const NONE: Span = Span::NONE;
        match self {
            Inline::Text(s, _) => Inline::Text(s.clone(), NONE),
            Inline::Bold(children, _) => Inline::Bold(strip_inlines(children), NONE),
            Inline::Italic(children, _) => Inline::Italic(strip_inlines(children), NONE),
            Inline::Underline(children, _) => Inline::Underline(strip_inlines(children), NONE),
            Inline::Strikethrough(children, _) => {
                Inline::Strikethrough(strip_inlines(children), NONE)
            }
            Inline::Code(s, _) => Inline::Code(s.clone(), NONE),
            Inline::Link {
                url,
                children,
                bare,
                ..
            } => Inline::Link {
                url: url.clone(),
                children: strip_inlines(children),
                bare: *bare,
                span: NONE,
            },
            Inline::Image { url, .. } => Inline::Image {
                url: url.clone(),
                span: NONE,
            },
            Inline::LineBreak(_) => Inline::LineBreak(NONE),
            Inline::SoftBreak(_) => Inline::SoftBreak(NONE),
            Inline::Verbatim(s, _) => Inline::Verbatim(s.clone(), NONE),
            Inline::Tagged(s, _) => Inline::Tagged(s.clone(), NONE),
            Inline::Macro(s, _) => Inline::Macro(s.clone(), NONE),
            Inline::Comment { content, kind, .. } => Inline::Comment {
                content: content.clone(),
                kind: *kind,
                span: NONE,
            },
            Inline::RawArea {
                content, one_line, ..
            } => Inline::RawArea {
                content: content.clone(),
                one_line: *one_line,
                span: NONE,
            },
            Inline::TaggedArea {
                content, one_line, ..
            } => Inline::TaggedArea {
                content: content.clone(),
                one_line: *one_line,
                span: NONE,
            },
        }
    }
}
