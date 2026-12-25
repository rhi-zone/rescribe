//! Muse AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Muse document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MuseDoc {
    /// `#name value` lines before the body, in source order.
    pub directives: Vec<Directive>,
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// A `#name value` line. The name is arbitrary; Muse itself only gives meaning
/// to some of them (`title`, `author`, `date`, `desc`, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct Directive {
    pub name: String,
    /// Unparsed. A value continued on further lines is joined with spaces.
    pub value: String,
    pub span: Span,
}

impl MuseDoc {
    /// The value of the last directive with this name, which is the one that
    /// takes effect.
    pub fn directive(&self, name: &str) -> Option<&str> {
        self.directives
            .iter()
            .rev()
            .find(|d| d.name == name)
            .map(|d| d.value.as_str())
    }

    /// Reset every span to [`Span::NONE`], for comparing documents.
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for d in &mut self.directives {
            d.span = Span::NONE;
        }
        strip_blocks(&mut self.blocks);
        self
    }
}

/// A `#name` line next to a heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingAnchor {
    pub name: String,
    /// Whether it is on the line below the heading, not the one above.
    pub below: bool,
}

/// How a quoted, centered or right-aligned block is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockSyntax {
    /// `<quote>`, `<center>`, `<right>`.
    #[default]
    Tag,
    /// An indented paragraph. Can only hold that one paragraph.
    Indent,
}

/// How a verse block is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerseSyntax {
    /// `<verse>`
    #[default]
    Tag,
    /// `> ` before each line.
    Marker,
}

/// How an example block is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeBlockSyntax {
    /// `<example>`
    #[default]
    Tag,
    /// `{{{` and `}}}`, a Text::Amuse extension.
    Braces,
}

/// How a comment is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentSyntax {
    /// `; text`
    #[default]
    Line,
    /// `<comment>`
    Tag,
}

/// Whether inline markup is written with punctuation (`*`, `**`, `=`) or with
/// a tag (`<em>`, `<strong>`, `<code>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkupSyntax {
    #[default]
    Punctuation,
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberStyle {
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    /// Items count up from `start`. An item with another number starts a new
    /// list, unless that number is 1, which means "the next one".
    Ordered {
        style: NumberStyle,
        start: u32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub children: Vec<Block>,
    pub span: Span,
}

/// A term and its descriptions (`term :: first`, then `:: second`).
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionItem {
    pub term: Vec<Inline>,
    pub descriptions: Vec<Vec<Block>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerseLine {
    /// Columns of leading whitespace, which verse preserves.
    pub indent: usize,
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnAlign {
    /// `---`
    Unspecified,
    /// `:---`
    Left,
    /// `---:`
    Right,
    /// `:---:`
    Center,
    /// `--- 30 ---`: a width in percent (Text::Amuse).
    Width(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    /// `| cell |`
    Body,
    /// `|| cell ||`, or the row above an alignment row.
    Header,
    /// `||| cell |||`
    Footer,
    /// `|+ caption +|`, held as a single cell.
    Caption,
    /// `|---+---|`. Has no cells.
    Rule,
    /// `| --- | :-: |`. Has no cells.
    Alignment(Vec<ColumnAlign>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub kind: RowKind,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

/// A tagged block other than a quote or a centered or right-aligned block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionKind {
    /// `<biblio>`
    Biblio,
    /// `<play>`
    Play,
    /// `<div style="..." id="...">`
    Div(Vec<(String, String)>),
    /// `<[it]>`
    Language(String),
    /// `<<<` to `>>>`
    RightToLeft,
    /// `>>>` to `<<<`
    LeftToRight,
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    Heading {
        level: u8,
        anchor: Option<HeadingAnchor>,
        inlines: Vec<Inline>,
        span: Span,
    },
    CodeBlock {
        content: String,
        syntax: CodeBlockSyntax,
        span: Span,
    },
    Blockquote {
        children: Vec<Block>,
        syntax: BlockSyntax,
        span: Span,
    },
    List {
        kind: ListKind,
        /// How many more columns the markers are indented by than they have to
        /// be to belong where they are. A list that is indented by at least two
        /// columns less than the one before it is a separate list.
        indent: usize,
        items: Vec<ListItem>,
        span: Span,
    },
    DefinitionList {
        /// As for `List`.
        indent: usize,
        items: Vec<DefinitionItem>,
        span: Span,
    },
    HorizontalRule {
        span: Span,
    },
    /// Five asterisks, indented by six or more columns.
    PageBreak {
        span: Span,
    },
    /// Keeps line breaks and leading whitespace.
    Verse {
        lines: Vec<VerseLine>,
        syntax: VerseSyntax,
        span: Span,
    },
    CenteredBlock {
        children: Vec<Block>,
        syntax: BlockSyntax,
        span: Span,
    },
    RightBlock {
        children: Vec<Block>,
        syntax: BlockSyntax,
        span: Span,
    },
    Region {
        kind: RegionKind,
        children: Vec<Block>,
        span: Span,
    },
    /// `<literal style="..." exact="t">`: passed through to the output
    /// unescaped if publishing in this style, or with `exact` unset, one
    /// derived from it.
    LiteralBlock {
        style: Option<String>,
        exact: bool,
        content: String,
        span: Span,
    },
    /// `<src lang="...">`
    SrcBlock {
        lang: Option<String>,
        content: String,
        span: Span,
    },
    Comment {
        content: String,
        syntax: CommentSyntax,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        span: Span,
    },
    /// A `table.el` grid (`+---+---+`), kept as source text.
    GridTable {
        content: String,
        span: Span,
    },
    /// A tag Emacs Muse runs while publishing, such as `<lisp>`, over several
    /// lines. Kept as source, tags included.
    Evaluated {
        source: String,
        span: Span,
    },
    /// `[1] text`, or `{1} text` for a secondary footnote.
    FootnoteDef {
        label: String,
        secondary: bool,
        children: Vec<Block>,
        span: Span,
    },
}

/// An inline tag with no dedicated [`Inline`] variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanKind {
    /// `<sc>`
    SmallCaps,
    /// `<sf>`
    SansSerif,
    /// `<class name="...">`
    Class(String),
    /// `<[it]>`
    Language(String),
    /// `<<<text>>>`
    RightToLeft,
    /// `>>>text<<<`
    LeftToRight,
}

/// Inline element.
///
/// `<verbatim>` has no node of its own: it only says that its content isn't
/// markup, which is what [`Inline::Text`] means.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    SoftBreak(Span),
    /// `~~`
    NonBreakingSpace(Span),
    Bold(Vec<Inline>, MarkupSyntax, Span),
    Italic(Vec<Inline>, MarkupSyntax, Span),
    /// A line break in the source becomes a space.
    Code(String, MarkupSyntax, Span),
    Link {
        url: String,
        /// Empty if the link has no description.
        children: Vec<Inline>,
        span: Span,
    },
    /// `_underline_` (Emacs Muse only)
    Underline(Vec<Inline>, Span),
    /// `<del>`
    Strikethrough(Vec<Inline>, Span),
    /// `<sup>`
    Superscript(Vec<Inline>, Span),
    /// `<sub>`
    Subscript(Vec<Inline>, Span),
    /// `[1]`, or `{1}` for a secondary footnote.
    FootnoteRef {
        label: String,
        secondary: bool,
        span: Span,
    },
    /// `<br>`
    LineBreak(Span),
    /// `#name` at the start of a line.
    Anchor {
        name: String,
        span: Span,
    },
    /// `[[image.png 50 r][caption]]`
    Image {
        src: String,
        /// Width in percent, float (`r`, `l`, `f`) and rotation, as written.
        options: Option<String>,
        children: Vec<Inline>,
        span: Span,
    },
    Span {
        kind: SpanKind,
        children: Vec<Inline>,
        span: Span,
    },
    /// `<ruby>base|text</ruby>`
    Ruby {
        base: String,
        text: String,
        span: Span,
    },
    /// `<math>`
    Math(String, Span),
    /// `<literal style="...">` inside a paragraph.
    Literal {
        style: Option<String>,
        exact: bool,
        content: String,
        span: Span,
    },
    /// A tag Emacs Muse runs while publishing, such as `<lisp>` or
    /// `<include file="...">`. Kept as source, tags included.
    Evaluated {
        source: String,
        span: Span,
    },
    /// `<cite type="...">`
    Cite {
        kind: Option<String>,
        content: String,
        span: Span,
    },
}

fn strip_blocks(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, span } | Block::Heading { inlines, span, .. } => {
                strip_inlines(inlines);
                *span = Span::NONE;
            }
            Block::Blockquote { children, span, .. }
            | Block::CenteredBlock { children, span, .. }
            | Block::RightBlock { children, span, .. }
            | Block::Region { children, span, .. }
            | Block::FootnoteDef { children, span, .. } => {
                strip_blocks(children);
                *span = Span::NONE;
            }
            Block::List { items, span, .. } => {
                for item in items {
                    strip_blocks(&mut item.children);
                    item.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::DefinitionList { items, span, .. } => {
                for item in items {
                    strip_inlines(&mut item.term);
                    for d in &mut item.descriptions {
                        strip_blocks(d);
                    }
                    item.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::Verse { lines, span, .. } => {
                for line in lines {
                    strip_inlines(&mut line.inlines);
                    line.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::Table { rows, span } => {
                for row in rows {
                    for cell in &mut row.cells {
                        strip_inlines(&mut cell.inlines);
                        cell.span = Span::NONE;
                    }
                    row.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::CodeBlock { span, .. }
            | Block::HorizontalRule { span }
            | Block::PageBreak { span }
            | Block::LiteralBlock { span, .. }
            | Block::SrcBlock { span, .. }
            | Block::Comment { span, .. }
            | Block::GridTable { span, .. }
            | Block::Evaluated { span, .. } => *span = Span::NONE,
        }
    }
}

fn strip_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Bold(children, _, span)
            | Inline::Italic(children, _, span)
            | Inline::Underline(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span)
            | Inline::Link { children, span, .. }
            | Inline::Image { children, span, .. }
            | Inline::Span { children, span, .. } => {
                strip_inlines(children);
                *span = Span::NONE;
            }
            Inline::Text(_, span)
            | Inline::SoftBreak(span)
            | Inline::NonBreakingSpace(span)
            | Inline::Code(_, _, span)
            | Inline::FootnoteRef { span, .. }
            | Inline::LineBreak(span)
            | Inline::Anchor { span, .. }
            | Inline::Ruby { span, .. }
            | Inline::Math(_, span)
            | Inline::Literal { span, .. }
            | Inline::Cite { span, .. }
            | Inline::Evaluated { span, .. } => *span = Span::NONE,
        }
    }
}
