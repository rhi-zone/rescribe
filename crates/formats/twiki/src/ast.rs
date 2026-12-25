//! TWiki AST. Every node carries the byte range of its full construct, delimiters included.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed TWiki document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TwikiDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// Marker family of a [`Block::List`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListStyle {
    /// `*`
    Bullet,
    /// `1.`
    Decimal,
    /// `A.`
    UpperAlpha,
    /// `a.`
    LowerAlpha,
    /// `I.`
    UpperRoman,
    /// `i.`
    LowerRoman,
}

impl ListStyle {
    pub fn is_ordered(self) -> bool {
        self != ListStyle::Bullet
    }
}

/// Which tag delimits a [`Block::CodeBlock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeTag {
    Verbatim,
    /// `<pre>`: unlike `<verbatim>`, HTML in the content is interpreted, so the content is
    /// HTML source.
    Pre,
}

/// Cell alignment, expressed in TWiki by the spaces around the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CellAlign {
    #[default]
    Default,
    Center,
    Right,
}

/// Block-level element.
///
/// `attrs` fields hold the raw source between the tag name and `>`, including the leading
/// space; empty when the tag has no attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    Heading {
        /// 1 to 6.
        level: u8,
        /// `---+!!`: left out of `%TOC%`.
        no_toc: bool,
        /// Written as `<h1>` to `<h6>` on a line of its own.
        html: bool,
        inlines: Vec<Inline>,
        span: Span,
    },
    CodeBlock {
        content: String,
        tag: CodeTag,
        attrs: String,
        span: Span,
    },
    /// `<literal>`: HTML passed through untouched.
    Literal {
        content: String,
        attrs: String,
        span: Span,
    },
    /// An HTML comment standing on its own; `content` excludes the delimiters.
    Comment {
        content: String,
        span: Span,
    },
    List {
        style: ListStyle,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        span: Span,
    },
    HorizontalRule {
        /// Written as `<hr />`.
        html: bool,
        span: Span,
    },
    /// A variable (macro) standing on its own, such as `%TOC%`.
    RawBlock {
        content: String,
        span: Span,
    },
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    Blockquote {
        attrs: String,
        children: Vec<Block>,
        span: Span,
    },
}

/// A list item: its text, then the blocks nested in it.
///
/// TWiki has no paragraph break inside an item, so a [`Block::Paragraph`] child only survives
/// when it follows another kind of child; directly after `inlines` it reads as their
/// continuation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListItem {
    /// The number written in the source, when it isn't the conventional `1`. TWiki numbers
    /// items by position whatever is written.
    pub number: Option<u32>,
    /// Icon list: the `name` in `* icon:name text`.
    pub icon: Option<String>,
    pub inlines: Vec<Inline>,
    pub children: Vec<Block>,
    pub span: Span,
}

/// A definition list item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefinitionItem {
    /// Written in the deprecated form, without the `$`.
    pub legacy: bool,
    pub term: Vec<Inline>,
    pub desc: Vec<Inline>,
    pub children: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    /// Blocks of a multi-line cell, `|>> ... <<|`. When there are any, `inlines` is empty and
    /// the cell is neither a header nor aligned.
    pub children: Vec<Block>,
    pub is_header: bool,
    pub align: CellAlign,
    /// Columns covered; at least 1.
    pub colspan: u32,
    /// `|^|`: the cell above extends into this one. `inlines` is empty.
    pub continues_above: bool,
    pub span: Span,
}

impl Default for TableCell {
    fn default() -> Self {
        TableCell {
            inlines: Vec::new(),
            children: Vec::new(),
            is_header: false,
            align: CellAlign::Default,
            colspan: 1,
            continues_above: false,
            span: Span::NONE,
        }
    }
}

/// Inline element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String, Span),
    /// Text spelled differently in the source: `!WikiWord`, `<nop>Word`, `&lt;`, `%VBAR%`, or
    /// a backslash-newline (whose `text` is empty). A backslash at the very end of a text, where
    /// it could join the next line, is reported with the source `&#92;`.
    Escape {
        source: String,
        text: String,
        span: Span,
    },
    /// A line end inside a paragraph or list item.
    SoftBreak {
        span: Span,
    },
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    BoldItalic(Vec<Inline>, Span),
    /// `=code=`. The content is source text: HTML entities in it are not decoded.
    Code(String, Span),
    /// `==code==`. Same content rule as [`Inline::Code`].
    BoldCode(String, Span),
    /// `<verbatim>` or `<pre>` that doesn't start a line. The content rules are those of
    /// [`Block::CodeBlock`]; it may contain line ends.
    Verbatim {
        content: String,
        tag: CodeTag,
        attrs: String,
        span: Span,
    },
    /// `[[url][label]]`, or `[[url]]` when `label` is empty.
    Link {
        url: String,
        label: Vec<Inline>,
        span: Span,
    },
    /// A bare URL or e-mail address.
    Autolink {
        url: String,
        email: bool,
        span: Span,
    },
    LineBreak {
        /// `<br />` rather than `%BR%`.
        html: bool,
        span: Span,
    },
    /// `<del>`
    Strikethrough(Vec<Inline>, Span),
    Superscript(Vec<Inline>, Span),
    Subscript(Vec<Inline>, Span),
    /// `<u>`
    Underline(Vec<Inline>, Span),
    /// Any other paired inline HTML element, and the four above when they have attributes.
    Element {
        tag: String,
        attrs: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// `<img>`. Attribute values are source text: HTML entities in them are not decoded.
    Image {
        url: String,
        alt: String,
        /// Attributes other than `src` and `alt`, in source order.
        attrs: Vec<(String, String)>,
        span: Span,
    },
    /// A variable (macro), a TWiki-specific tag, or `!!` inside a heading.
    RawInline {
        content: String,
        span: Span,
    },
    /// An HTML tag with no partner, an HTML comment, or a whole `<script>`, `<style>` or
    /// `<textarea>` element.
    Html {
        content: String,
        span: Span,
    },
    /// An automatic topic link, with its web prefix and anchor if written.
    WikiWord {
        word: String,
        span: Span,
    },
    /// `#AnchorName` at the start of a line; `name` excludes the `#`.
    Anchor {
        name: String,
        span: Span,
    },
}

impl TwikiDoc {
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        strip_blocks(&mut self.blocks);
        self
    }
}

impl Block {
    pub fn strip_spans(mut self) -> Self {
        strip_blocks(std::slice::from_mut(&mut self));
        self
    }
}

impl Inline {
    pub fn strip_spans(mut self) -> Self {
        strip_inlines(std::slice::from_mut(&mut self));
        self
    }
}

fn strip_blocks(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, span } | Block::Heading { inlines, span, .. } => {
                strip_inlines(inlines);
                *span = Span::NONE;
            }
            Block::CodeBlock { span, .. }
            | Block::Literal { span, .. }
            | Block::Comment { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::RawBlock { span, .. } => *span = Span::NONE,
            Block::List { items, span, .. } => {
                for item in items {
                    strip_inlines(&mut item.inlines);
                    strip_blocks(&mut item.children);
                    item.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::Table { rows, span } => {
                for row in rows {
                    for cell in &mut row.cells {
                        strip_inlines(&mut cell.inlines);
                        strip_blocks(&mut cell.children);
                        cell.span = Span::NONE;
                    }
                    row.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::DefinitionList { items, span } => {
                for item in items {
                    strip_inlines(&mut item.term);
                    strip_inlines(&mut item.desc);
                    strip_blocks(&mut item.children);
                    item.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::Blockquote { children, span, .. } => {
                strip_blocks(children);
                *span = Span::NONE;
            }
        }
    }
}

fn strip_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::BoldItalic(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span)
            | Inline::Underline(children, span)
            | Inline::Element { children, span, .. }
            | Inline::Link {
                label: children,
                span,
                ..
            } => {
                strip_inlines(children);
                *span = Span::NONE;
            }
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::BoldCode(_, span)
            | Inline::Escape { span, .. }
            | Inline::SoftBreak { span }
            | Inline::Autolink { span, .. }
            | Inline::LineBreak { span, .. }
            | Inline::Image { span, .. }
            | Inline::RawInline { span, .. }
            | Inline::Verbatim { span, .. }
            | Inline::Html { span, .. }
            | Inline::WikiWord { span, .. }
            | Inline::Anchor { span, .. } => *span = Span::NONE,
        }
    }
}
