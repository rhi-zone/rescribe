//! VimWiki AST types.
//!
//! Every node carries the byte range of its full construct, delimiters included, in the
//! original input. [`VimwikiDoc::strip_spans`] resets them for structural comparison.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed VimWiki document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VimwikiDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    Heading {
        /// 1 to 6.
        level: usize,
        /// The heading line is indented, which vimwiki renders centered.
        centered: bool,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `{{{attributes` ... `}}}`
    CodeBlock {
        /// Verbatim text after `{{{`: a language name, or HTML attributes such as
        /// `class="brush: python"`.
        attributes: Option<String>,
        /// Every line is terminated by `\n`, so an empty block (`""`) and a block holding one
        /// blank line (`"\n"`) differ.
        content: String,
        span: Span,
    },
    /// `{{$%environment%` ... `}}$`
    MathBlock {
        environment: Option<String>,
        /// Every line is terminated by `\n`, as in `CodeBlock`.
        content: String,
        span: Span,
    },
    Blockquote {
        style: QuoteStyle,
        blocks: Vec<Block>,
        span: Span,
    },
    List {
        ordered: bool,
        /// Column of the item markers; a tab counts as 8.
        indent: usize,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        /// The table is indented, which vimwiki renders centered.
        centered: bool,
        rows: Vec<TableRow>,
        span: Span,
    },
    HorizontalRule {
        span: Span,
    },
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `%title`, `%date`, `%template` or `%nohtml`. A line of its own, which does not interrupt the block
    /// around it: in a paragraph or table it is an `Inline` or `TableRow` instead.
    Placeholder {
        kind: PlaceholderKind,
        value: Option<String>,
        span: Span,
    },
    /// `%plainhtml`: the rest of the line goes to the HTML output unchanged.
    PlainHtml {
        html: String,
        span: Span,
    },
    /// A comment outside a paragraph or table. Never `CommentStyle::Inline`.
    Comment {
        style: CommentStyle,
        text: String,
        span: Span,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    /// Lines prefixed with `>`; can nest and hold several paragraphs.
    Arrow,
    /// Lines indented by four or more blanks; holds a single paragraph.
    Indented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceholderKind {
    Title,
    Date,
    Template,
    NoHtml,
}

impl PlaceholderKind {
    /// The directive's name, without the `%`.
    pub fn name(self) -> &'static str {
        match self {
            PlaceholderKind::Title => "title",
            PlaceholderKind::Date => "date",
            PlaceholderKind::Template => "template",
            PlaceholderKind::NoHtml => "nohtml",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentStyle {
    /// `%% text`, a whole line.
    Line,
    /// `%%+ text +%%` on a line of its own, or continuing over several from the end of a construct
    /// that cannot hold it, such as a heading.
    Block,
    /// `%%+ text +%%` among the inlines of its line.
    Inline,
}

/// `term:: definition`, or a term followed by `:: definition` lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionItem {
    /// Empty when the list starts with a definition that has no term.
    pub term: Vec<Inline>,
    pub definitions: Vec<Definition>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    /// Written on the term's own line rather than on a following `::` line.
    pub on_term_line: bool,
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// Marker as written: `*`, `-`, `#`, `1.`, `1)`, `iv)`, `B)`. When empty, the emitter picks
    /// `*` or the item's number.
    pub marker: String,
    /// Character between the checkbox brackets; see [`ListItem::checked`].
    pub checkbox: Option<char>,
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl ListItem {
    /// Whether the item's task is complete. `None` without a checkbox. Partial progress
    /// (`.`, `o`, `O`) and rejection (`-`) count as not complete.
    pub fn checked(&self) -> Option<bool> {
        self.checkbox.map(|c| matches!(c, 'X' | 'x'))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableRow {
    Cells {
        cells: Vec<TableCell>,
        span: Span,
    },
    /// `|---|:--:|`. The rows above the last separator are the table's header.
    Separator {
        columns: Vec<ColumnAlign>,
        span: Span,
    },
    /// A comment line between rows. Never `CommentStyle::Inline`.
    Comment {
        style: CommentStyle,
        text: String,
        span: Span,
    },
    Placeholder {
        kind: PlaceholderKind,
        value: Option<String>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub kind: CellKind,
    /// Only comments unless `kind` is `Normal`.
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Normal,
    /// `>`: the cell to the left spans this one.
    SpanLeft,
    /// `\/`: the cell above spans this one.
    SpanUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnAlign {
    Default,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeDelimiter {
    Backtick,
    /// `{{{code}}}` within a line.
    Braces,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String, Span),
    /// Line break in the source, with no meaning of its own.
    SoftBreak(Span),
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    Superscript(Vec<Inline>, Span),
    Subscript(Vec<Inline>, Span),
    Code(String, CodeDelimiter, Span),
    Math(String, Span),
    Link {
        url: String,
        /// `None` for `[[url]]`, which displays the target itself.
        description: Option<Vec<Inline>>,
        span: Span,
    },
    /// `{{url|alt|style}}`
    Image {
        url: String,
        alt: Option<String>,
        /// Everything after the second `|`, verbatim, e.g. `style="width:150px"`.
        style: Option<String>,
        span: Span,
    },
    /// A raw URL in running text.
    Url(String, Span),
    /// `:one:two:`
    Tags(Vec<String>, Span),
    /// An HTML tag that vimwiki passes on to its output, such as `<br>`, `<sub>` or `</sub>`; see
    /// [`html_tag`].
    Html(String, Span),
    /// `TODO`, `DONE`, `STARTED`, `FIXME`, `FIXED` or `XXX` as a word.
    Keyword(String, Span),
    Comment {
        style: CommentStyle,
        text: String,
        span: Span,
    },
    /// A placeholder on a line of its own within a paragraph.
    Placeholder {
        kind: PlaceholderKind,
        value: Option<String>,
        span: Span,
    },
}

/// Name of an HTML tag without attributes, and whether it is a closing tag.
pub fn html_tag(source: &str) -> Option<(&str, bool)> {
    let inner = source.strip_prefix('<')?.strip_suffix('>')?;
    let (name, closing) = match inner.strip_prefix('/') {
        Some(name) => (name, true),
        None => (inner, false),
    };
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric())).then_some((name, closing))
}

impl VimwikiDoc {
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        strip_blocks(&mut self.blocks);
        self
    }
}

impl Block {
    /// Language of a code block, unless it has HTML attributes instead.
    pub fn language(&self) -> Option<&str> {
        match self {
            Block::CodeBlock {
                attributes: Some(attributes),
                ..
            } if !attributes.contains(['=', ' ', '\t']) => Some(attributes),
            _ => None,
        }
    }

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
                *span = Span::NONE;
                strip_inlines(inlines);
            }
            Block::Blockquote { blocks, span, .. } => {
                *span = Span::NONE;
                strip_blocks(blocks);
            }
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    strip_blocks(&mut item.blocks);
                }
            }
            Block::Table { rows, span, .. } => {
                *span = Span::NONE;
                for row in rows {
                    match row {
                        TableRow::Cells { cells, span } => {
                            *span = Span::NONE;
                            for cell in cells {
                                cell.span = Span::NONE;
                                strip_inlines(&mut cell.inlines);
                            }
                        }
                        TableRow::Separator { span, .. }
                        | TableRow::Comment { span, .. }
                        | TableRow::Placeholder { span, .. } => {
                            *span = Span::NONE;
                        }
                    }
                }
            }
            Block::DefinitionList { items, span } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    strip_inlines(&mut item.term);
                    for definition in &mut item.definitions {
                        definition.span = Span::NONE;
                        strip_inlines(&mut definition.inlines);
                    }
                }
            }
            Block::CodeBlock { span, .. }
            | Block::MathBlock { span, .. }
            | Block::HorizontalRule { span }
            | Block::Placeholder { span, .. }
            | Block::PlainHtml { span, .. }
            | Block::Comment { span, .. } => *span = Span::NONE,
        }
    }
}

fn strip_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span) => {
                *span = Span::NONE;
                strip_inlines(children);
            }
            Inline::Link {
                description, span, ..
            } => {
                *span = Span::NONE;
                if let Some(description) = description {
                    strip_inlines(description);
                }
            }
            Inline::Text(_, span)
            | Inline::SoftBreak(span)
            | Inline::Code(_, _, span)
            | Inline::Math(_, span)
            | Inline::Image { span, .. }
            | Inline::Url(_, span)
            | Inline::Tags(_, span)
            | Inline::Html(_, span)
            | Inline::Keyword(_, span)
            | Inline::Placeholder { span, .. }
            | Inline::Comment { span, .. } => *span = Span::NONE,
        }
    }
}
