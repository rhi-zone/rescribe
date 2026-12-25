//! The Haddock AST. Every node carries the byte range of its full construct,
//! delimiters included.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Haddock document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HaddockDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl HaddockDoc {
    /// Replace every span with [`Span::NONE`], for structural comparison.
    pub fn strip_spans(mut self) -> Self {
        self.map_spans(&|_| Span::NONE);
        self
    }

    pub(crate) fn map_spans(&mut self, f: &impl Fn(Span) -> Span) {
        self.span = f(self.span);
        for block in &mut self.blocks {
            block.map_spans(f);
        }
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// `= Title`, one to six `=`.
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Bird tracks: `> code`, whose text is literal.
    CodeBlock {
        content: String,
        span: Span,
    },
    /// `@ ... @` as a block of its own, in which markup is active.
    AtCodeBlock {
        inlines: Vec<Inline>,
        /// Whether the delimiters are on lines of their own. Otherwise this is
        /// a paragraph consisting of a single `@...@`, which Haddock also
        /// renders as a code block.
        fenced: bool,
        span: Span,
    },
    UnorderedList {
        items: Vec<ListItem>,
        span: Span,
    },
    OrderedList {
        items: Vec<ListItem>,
        span: Span,
    },
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `>>> expression` and the result lines below it. A `<BLANKLINE>` result
    /// line is an empty line in `result`.
    DocTest {
        expression: String,
        result: Option<String>,
        span: Span,
    },
    /// `prop> expression`
    Property {
        content: String,
        span: Span,
    },
    /// `@since 1.2.3`
    Since {
        version: String,
        span: Span,
    },
    /// Grid table.
    Table {
        header: Vec<TableRow>,
        body: Vec<TableRow>,
        span: Span,
    },
}

/// Item of an unordered or ordered list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub marker: ListMarker,
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// The first two belong to unordered lists, the others to ordered lists.
/// Haddock lets the markers of one list differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListMarker {
    /// `*`
    Asterisk,
    /// `-`
    Dash,
    /// `(1)`, with the digits as written.
    Paren(String),
    /// `1.`, with the digits as written.
    Dot(String),
}

/// `[term]: description`
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionItem {
    pub term: Vec<Inline>,
    /// Of `[term]:`.
    pub term_span: Span,
    /// Whether the term is followed by `:`; leaving it out is deprecated.
    pub colon: bool,
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub colspan: usize,
    pub rowspan: usize,
    /// From the cell's top left corner to its bottom right corner. The cells
    /// of a row share source lines, so their ranges overlap.
    pub span: Span,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Text with escapes and character references decoded. Line breaks of the
    /// source are kept as `\n`.
    Text(String, Span),
    /// `@code@`, in which markup is active.
    Code(Vec<Inline>, Span),
    /// `__bold__`
    Strong(Vec<Inline>, Span),
    /// `/emphasis/`
    Emphasis(Vec<Inline>, Span),
    /// `'name'`
    Identifier {
        /// `v` or `t`, directly before the opening quote.
        namespace: Option<char>,
        /// `'` or `` ` ``; need not equal `close`.
        open: char,
        name: String,
        close: char,
        span: Span,
    },
    /// `"Module"` or `[label]("Module")`. `module` includes an `#anchor`.
    ModuleLink {
        module: String,
        label: Option<Vec<Inline>>,
        span: Span,
    },
    Link {
        url: String,
        /// Empty if the source gives no label.
        label: Vec<Inline>,
        syntax: LinkSyntax,
        span: Span,
    },
    Image {
        url: String,
        alt: Vec<Inline>,
        syntax: ImageSyntax,
        span: Span,
    },
    /// `#name#`
    Anchor(String, Span),
    /// `\(tex\)`
    MathInline(String, Span),
    /// `\[tex\]`
    MathDisplay(String, Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSyntax {
    /// A bare `http://`, `https://` or `ftp://` URL.
    Auto,
    /// `<url label>`; the label is plain text.
    Angle,
    /// `[label](url)`
    Markdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSyntax {
    /// `<<url title>>`; the title is plain text.
    Angle,
    /// `![alt](url)`
    Markdown,
}

fn map_all(inlines: &mut [Inline], f: &impl Fn(Span) -> Span) {
    for inline in inlines {
        inline.map_spans(f);
    }
}

impl Block {
    pub fn span(&self) -> Span {
        match self {
            Block::Heading { span, .. }
            | Block::Paragraph { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::AtCodeBlock { span, .. }
            | Block::UnorderedList { span, .. }
            | Block::OrderedList { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::DocTest { span, .. }
            | Block::Property { span, .. }
            | Block::Since { span, .. }
            | Block::Table { span, .. } => *span,
        }
    }

    pub fn strip_spans(mut self) -> Self {
        self.map_spans(&|_| Span::NONE);
        self
    }

    fn map_spans(&mut self, f: &impl Fn(Span) -> Span) {
        match self {
            Block::Heading { inlines, span, .. }
            | Block::Paragraph { inlines, span }
            | Block::AtCodeBlock { inlines, span, .. } => {
                *span = f(*span);
                map_all(inlines, f);
            }
            Block::CodeBlock { span, .. }
            | Block::DocTest { span, .. }
            | Block::Property { span, .. }
            | Block::Since { span, .. } => *span = f(*span),
            Block::UnorderedList { items, span } | Block::OrderedList { items, span } => {
                *span = f(*span);
                for item in items {
                    item.span = f(item.span);
                    for block in &mut item.blocks {
                        block.map_spans(f);
                    }
                }
            }
            Block::DefinitionList { items, span } => {
                *span = f(*span);
                for item in items {
                    item.span = f(item.span);
                    item.term_span = f(item.term_span);
                    map_all(&mut item.term, f);
                    for block in &mut item.blocks {
                        block.map_spans(f);
                    }
                }
            }
            Block::Table { header, body, span } => {
                *span = f(*span);
                for row in header.iter_mut().chain(body) {
                    row.span = f(row.span);
                    for cell in &mut row.cells {
                        cell.span = f(cell.span);
                        map_all(&mut cell.inlines, f);
                    }
                }
            }
        }
    }
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Strong(_, span)
            | Inline::Emphasis(_, span)
            | Inline::Anchor(_, span)
            | Inline::MathInline(_, span)
            | Inline::MathDisplay(_, span)
            | Inline::Identifier { span, .. }
            | Inline::ModuleLink { span, .. }
            | Inline::Link { span, .. }
            | Inline::Image { span, .. } => *span,
        }
    }

    pub fn strip_spans(mut self) -> Self {
        self.map_spans(&|_| Span::NONE);
        self
    }

    fn map_spans(&mut self, f: &impl Fn(Span) -> Span) {
        match self {
            Inline::Text(_, span)
            | Inline::Anchor(_, span)
            | Inline::MathInline(_, span)
            | Inline::MathDisplay(_, span)
            | Inline::Identifier { span, .. } => *span = f(*span),
            Inline::Code(children, span)
            | Inline::Strong(children, span)
            | Inline::Emphasis(children, span)
            | Inline::Link {
                label: children,
                span,
                ..
            }
            | Inline::Image {
                alt: children,
                span,
                ..
            } => {
                *span = f(*span);
                map_all(children, f);
            }
            Inline::ModuleLink { label, span, .. } => {
                *span = f(*span);
                map_all(label.as_deref_mut().unwrap_or_default(), f);
            }
        }
    }
}

/// Text content of inlines, without markup.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    fn collect(inlines: &[Inline], out: &mut String) {
        for inline in inlines {
            match inline {
                Inline::Text(s, _) | Inline::MathInline(s, _) | Inline::MathDisplay(s, _) => {
                    out.push_str(s);
                }
                Inline::Identifier { name, .. } => out.push_str(name),
                Inline::Code(children, _)
                | Inline::Strong(children, _)
                | Inline::Emphasis(children, _)
                | Inline::Image { alt: children, .. } => collect(children, out),
                Inline::Link { url, label, .. } if label.is_empty() => out.push_str(url),
                Inline::Link { label, .. } => collect(label, out),
                Inline::ModuleLink { module, label, .. } => match label {
                    Some(label) if !label.is_empty() => collect(label, out),
                    _ => out.push_str(module),
                },
                Inline::Anchor(..) => {}
            }
        }
    }
    let mut out = String::new();
    collect(inlines, &mut out);
    out
}
