//! The Creole AST. Every node carries the byte range it covers in the input.

pub use rescribe_format_api::Span;
pub use rescribe_format_api::{Diagnostic, Severity};

/// A parsed Creole document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreoleDoc {
    pub blocks: Vec<Block>,
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `= text =`. Creole 1.0 shows markup inside headings left unparsed, so
    /// the parser only ever puts one [`Inline::Text`] here, and the writers
    /// reduce anything else to its text.
    Heading {
        /// 1 to 6.
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `{{{` … `}}}` on lines of their own. Each line of `content` ends in `\n`.
    CodeBlock {
        content: String,
        span: Span,
    },
    /// Indented paragraphs (Creole Additions), one `Blockquote` per level.
    /// The syntax can only hold paragraphs and further blockquotes; writers
    /// put any other child after the quote.
    Blockquote {
        marker: QuoteMarker,
        children: Vec<Block>,
        span: Span,
    },
    List {
        ordered: bool,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        span: Span,
    },
    /// Definition list (Creole Additions).
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    HorizontalRule(Span),
}

/// The character that introduces an indented paragraph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuoteMarker {
    /// `>`
    #[default]
    Angle,
    /// `:`
    Colon,
}

impl QuoteMarker {
    pub fn as_char(self) -> char {
        match self {
            QuoteMarker::Angle => '>',
            QuoteMarker::Colon => ':',
        }
    }
}

/// A list item. The syntax can hold one paragraph followed by nested lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// A term with the descriptions that follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionItem {
    pub term: DefinitionTerm,
    pub descs: Vec<DefinitionDesc>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionTerm {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionDesc {
    /// Written as `; term: description` rather than on a line of its own.
    pub same_line: bool,
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub is_header: bool,
    pub inlines: Vec<Inline>,
    /// Starts at the cell's leading `|` and ends before the next one.
    pub span: Span,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String, Span),
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    /// `##…##` (Creole Additions, as are the next three and `Plugin`).
    Monospace(Vec<Inline>, Span),
    /// `^^…^^`
    Superscript(Vec<Inline>, Span),
    /// `,,…,,`
    Subscript(Vec<Inline>, Span),
    /// `__…__`
    Underline(Vec<Inline>, Span),
    /// Inline nowiki, `{{{…}}}`.
    Code(String, Span),
    Link {
        url: String,
        /// The description, holding only text and images. Empty when the
        /// source has none, in which case the link shows its URL.
        children: Vec<Inline>,
        syntax: LinkSyntax,
        span: Span,
    },
    Image {
        url: String,
        alt: Option<String>,
        span: Span,
    },
    /// `\\`
    LineBreak(Span),
    /// A line ending inside a paragraph, list item or definition.
    SoftBreak(Span),
    /// `<<<…>>>`, holding what is between the brackets.
    Placeholder(String, Span),
    /// `<<…>>`, holding what is between the brackets, uninterpreted.
    Plugin(String, Span),
}

/// How a link is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LinkSyntax {
    /// `[[url]]` or `[[url|description]]`
    #[default]
    Bracketed,
    /// `[[description -> url]]` (Creole Additions).
    Arrow,
    /// A free-standing URL. Only valid when `children` is empty and whatever
    /// follows the link ends a URL; writers use brackets when the URL itself
    /// can't stand alone.
    Free,
}

impl CreoleDoc {
    /// Replace every span with [`Span::NONE`], for structural comparison.
    pub fn strip_spans(mut self) -> Self {
        self.blocks.iter_mut().for_each(Block::clear_spans);
        self
    }
}

impl Block {
    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::HorizontalRule(span) => *span,
        }
    }

    fn clear_spans(&mut self) {
        match self {
            Block::Paragraph { inlines, span } | Block::Heading { inlines, span, .. } => {
                *span = Span::NONE;
                clear_inlines(inlines);
            }
            Block::CodeBlock { span, .. } | Block::HorizontalRule(span) => *span = Span::NONE,
            Block::Blockquote { children, span, .. } => {
                *span = Span::NONE;
                children.iter_mut().for_each(Block::clear_spans);
            }
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    item.blocks.iter_mut().for_each(Block::clear_spans);
                }
            }
            Block::Table { rows, span } => {
                *span = Span::NONE;
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        clear_inlines(&mut cell.inlines);
                    }
                }
            }
            Block::DefinitionList { items, span } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    item.term.span = Span::NONE;
                    clear_inlines(&mut item.term.inlines);
                    for desc in &mut item.descs {
                        desc.span = Span::NONE;
                        clear_inlines(&mut desc.inlines);
                    }
                }
            }
        }
    }
}

impl Inline {
    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, span)
            | Inline::Bold(_, span)
            | Inline::Italic(_, span)
            | Inline::Monospace(_, span)
            | Inline::Superscript(_, span)
            | Inline::Subscript(_, span)
            | Inline::Underline(_, span)
            | Inline::Plugin(_, span)
            | Inline::Code(_, span)
            | Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::LineBreak(span)
            | Inline::SoftBreak(span)
            | Inline::Placeholder(_, span) => *span,
        }
    }

    fn clear_spans(&mut self) {
        match self {
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Image { span, .. }
            | Inline::LineBreak(span)
            | Inline::SoftBreak(span)
            | Inline::Placeholder(_, span)
            | Inline::Plugin(_, span) => *span = Span::NONE,
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::Monospace(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span)
            | Inline::Underline(children, span)
            | Inline::Link { children, span, .. } => {
                *span = Span::NONE;
                clear_inlines(children);
            }
        }
    }
}

fn clear_inlines(inlines: &mut [Inline]) {
    inlines.iter_mut().for_each(Inline::clear_spans);
}

/// The text a reader would see for `inlines`, without markup.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    fn walk(inlines: &[Inline], out: &mut String) {
        for inline in inlines {
            match inline {
                Inline::Text(s, _)
                | Inline::Code(s, _)
                | Inline::Placeholder(s, _)
                | Inline::Plugin(s, _) => out.push_str(s),
                Inline::Bold(children, _)
                | Inline::Italic(children, _)
                | Inline::Monospace(children, _)
                | Inline::Superscript(children, _)
                | Inline::Subscript(children, _)
                | Inline::Underline(children, _) => walk(children, out),
                Inline::Link { url, children, .. } if children.is_empty() => out.push_str(url),
                Inline::Link { children, .. } => walk(children, out),
                Inline::Image { alt, .. } => out.push_str(alt.as_deref().unwrap_or_default()),
                Inline::LineBreak(_) => out.push('\n'),
                Inline::SoftBreak(_) => out.push(' '),
            }
        }
    }
    let mut out = String::new();
    walk(inlines, &mut out);
    out
}
