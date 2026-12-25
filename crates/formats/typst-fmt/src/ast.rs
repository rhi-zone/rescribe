//! AST types for Typst markup documents.
//!
//! `typst-syntax`'s own tree cannot be constructed by hand and spells out
//! every token, so this crate has a domain AST that both the readers and the
//! writers use.
//!
//! Typst source is a program: what `#foo(..)[..]` produces is only known
//! after evaluation. The AST records syntax. Calls to a few standard
//! functions have their own variants; any other call with one content block is
//! [`BlockKind::Call`]/[`InlineKind::Call`], and all remaining code is kept
//! verbatim in [`BlockKind::Raw`]/[`InlineKind::Raw`].
//!
//! # Canonical form
//!
//! The readers produce, and the writers expect:
//! - no two adjacent [`InlineKind::Text`] siblings;
//! - a run of whitespace as one space in a text, or as
//!   [`InlineKind::SoftBreak`] if it contains a newline;
//! - no whitespace at the edges of paragraphs, headings, terms, descriptions,
//!   table cells, captions and footnotes, nor next to an
//!   [`InlineKind::Block`], nor after [`InlineKind::LineBreak`].

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Typst document.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TypstDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Paragraph(Vec<Inline>),
    Heading {
        level: usize,
        body: Vec<Inline>,
    },
    CodeBlock {
        lang: Option<String>,
        content: String,
        /// Number of backticks; 0 is the `#raw(.., block: true)` form. The
        /// writers use a longer fence if the content needs it.
        fence: usize,
    },
    /// Consecutive `-` items, or consecutive `+`/`1.` items.
    List {
        ordered: bool,
        /// Whether no blank line separates the items.
        tight: bool,
        items: Vec<ListItem>,
    },
    /// Consecutive `/ term: description` items.
    DefinitionList {
        tight: bool,
        items: Vec<DefinitionItem>,
    },
    /// `#quote(args)[body]` standing on its own, or with `block: true`.
    Quote {
        args: Option<String>,
        body: Vec<Block>,
    },
    Table(Table),
    Figure(Figure),
    /// `#line(length: 100%)`.
    HorizontalRule,
    /// `#image(..)` standing on its own.
    Image(Image),
    /// Any other call standing on its own, `#name(args)[body]`. An empty
    /// `name` without `args` is a bare content block, `#[body]`.
    Call {
        name: String,
        /// Source between the parentheses; `None` without parentheses.
        args: Option<String>,
        body: Vec<Block>,
    },
    /// `<name>`, which Typst attaches to the preceding element.
    Label(String),
    /// A comment outside of any paragraph, with its delimiters.
    Comment(String),
    /// Verbatim source, including the leading `#`.
    Raw(String),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ListItem {
    /// The number of a `5.` marker; `None` for `+` and `-`.
    pub number: Option<u64>,
    pub blocks: Vec<Block>,
    /// Comments between this item and the next item of the same list.
    pub trailing_comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct DefinitionItem {
    pub term: Vec<Inline>,
    pub desc: Vec<Inline>,
    pub trailing_comments: Vec<Comment>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Comment {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Table {
    pub columns: usize,
    /// Source of a `columns` argument that is an array, e.g. `(1fr, auto)`.
    pub tracks: Option<String>,
    /// Source of the other named arguments.
    pub args: Option<String>,
    pub rows: Vec<TableRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RowKind {
    /// In `table.header(..)`.
    Header,
    #[default]
    Body,
    /// In `table.footer(..)`.
    Footer,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct TableRow {
    pub kind: RowKind,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableCell {
    pub colspan: usize,
    pub rowspan: usize,
    /// Source of the other named arguments of `table.cell(..)`.
    pub args: Option<String>,
    pub content: Vec<Inline>,
    pub span: Span,
}

impl Default for TableCell {
    fn default() -> Self {
        TableCell {
            colspan: 1,
            rowspan: 1,
            args: None,
            content: Vec::new(),
            span: Span::NONE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Figure {
    pub body: Vec<Block>,
    /// Whether the body is a content block. If not, it is a single
    /// [`BlockKind::Image`] or [`BlockKind::Table`], or empty.
    pub content: bool,
    pub caption: Option<Vec<Inline>>,
    /// Source of the other named arguments.
    pub args: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Image {
    pub url: String,
    pub alt: Option<String>,
    /// Source of the other named arguments.
    pub args: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inline {
    pub kind: InlineKind,
    pub span: Span,
}

/// How a link is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkForm {
    /// `https://example.com`; the body is empty.
    Bare,
    /// `#link("url")`; the body is empty.
    Call,
    /// `#link("url")[body]`.
    CallWithBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InlineKind {
    /// Literal text, with escapes resolved.
    Text(String),
    /// `*body*`, or `#strong[body]` if `call`.
    Strong {
        call: bool,
        body: Vec<Inline>,
    },
    /// `_body_`, or `#emph[body]` if `call`.
    Emph {
        call: bool,
        body: Vec<Inline>,
    },
    Underline(Vec<Inline>),
    Strike(Vec<Inline>),
    Subscript(Vec<Inline>),
    Superscript(Vec<Inline>),
    SmallCaps(Vec<Inline>),
    Footnote(Vec<Inline>),
    Code {
        lang: Option<String>,
        content: String,
        /// Number of backticks (1, or at least 3); 0 is the `#raw(..)` form.
        fence: usize,
    },
    Link {
        url: String,
        form: LinkForm,
        body: Vec<Inline>,
    },
    Image(Image),
    LineBreak,
    /// A newline in the source, equivalent to a space.
    SoftBreak,
    /// A blank line inside inline content, e.g. `#footnote[a\n\nb]`.
    Parbreak,
    /// Source between the dollar signs.
    MathInline(String),
    /// Source between the dollar signs, trimmed. Typst sets such an equation
    /// as a block even when text surrounds it.
    MathDisplay(String),
    /// An unescaped `"` or `'`, which Typst turns into a typographic quote.
    SmartQuote {
        double: bool,
    },
    /// `~`, `--`, `---`, `-?`, `...`, or `-` before a digit; see
    /// [`shorthand_char`].
    Shorthand(String),
    /// `@target` or `@target[supplement]`.
    Ref {
        target: String,
        supplement: Option<Vec<Inline>>,
    },
    Label(String),
    /// See [`BlockKind::Call`].
    Call {
        name: String,
        args: Option<String>,
        body: Vec<Inline>,
    },
    /// A comment, with its delimiters.
    Comment(String),
    /// Verbatim source, including the leading `#`.
    Raw(String),
    /// A block inside content that is otherwise inline, e.g. a list in a
    /// footnote or table cell.
    Block(Box<Block>),
}

impl From<BlockKind> for Block {
    fn from(kind: BlockKind) -> Self {
        Block {
            kind,
            span: Span::NONE,
        }
    }
}

impl From<InlineKind> for Inline {
    fn from(kind: InlineKind) -> Self {
        Inline {
            kind,
            span: Span::NONE,
        }
    }
}

/// The character a [`InlineKind::Shorthand`] stands for.
pub fn shorthand_char(shorthand: &str) -> Option<char> {
    typst_syntax::ast::Shorthand::LIST
        .iter()
        .find(|(s, _)| *s == shorthand)
        .map(|&(_, c)| c)
}

/// The direct child lists of a node.
#[derive(Default)]
struct Children<'a> {
    blocks: Vec<&'a mut Vec<Block>>,
    inlines: Vec<&'a mut Vec<Inline>>,
    spans: Vec<&'a mut Span>,
}

fn block_children(block: &mut Block) -> Children<'_> {
    let mut c = Children::default();
    c.spans.push(&mut block.span);
    match &mut block.kind {
        BlockKind::Paragraph(v) | BlockKind::Heading { body: v, .. } => c.inlines.push(v),
        BlockKind::List { items, .. } => {
            for item in items {
                c.blocks.push(&mut item.blocks);
                c.spans.push(&mut item.span);
                c.spans
                    .extend(item.trailing_comments.iter_mut().map(|x| &mut x.span));
            }
        }
        BlockKind::DefinitionList { items, .. } => {
            for item in items {
                c.inlines.push(&mut item.term);
                c.inlines.push(&mut item.desc);
                c.spans.push(&mut item.span);
                c.spans
                    .extend(item.trailing_comments.iter_mut().map(|x| &mut x.span));
            }
        }
        BlockKind::Quote { body, .. } | BlockKind::Call { body, .. } => c.blocks.push(body),
        BlockKind::Table(table) => {
            for row in &mut table.rows {
                c.spans.push(&mut row.span);
                for cell in &mut row.cells {
                    c.spans.push(&mut cell.span);
                    c.inlines.push(&mut cell.content);
                }
            }
        }
        BlockKind::Figure(figure) => {
            c.blocks.push(&mut figure.body);
            c.inlines.extend(figure.caption.as_mut());
        }
        BlockKind::CodeBlock { .. }
        | BlockKind::HorizontalRule
        | BlockKind::Image(_)
        | BlockKind::Label(_)
        | BlockKind::Comment(_)
        | BlockKind::Raw(_) => {}
    }
    c
}

pub(crate) fn inline_children(kind: &mut InlineKind) -> Option<&mut Vec<Inline>> {
    match kind {
        InlineKind::Strong { body, .. }
        | InlineKind::Emph { body, .. }
        | InlineKind::Underline(body)
        | InlineKind::Strike(body)
        | InlineKind::Subscript(body)
        | InlineKind::Superscript(body)
        | InlineKind::SmallCaps(body)
        | InlineKind::Footnote(body)
        | InlineKind::Link { body, .. }
        | InlineKind::Call { body, .. } => Some(body),
        InlineKind::Ref { supplement, .. } => supplement.as_mut(),
        _ => None,
    }
}

impl TypstDoc {
    /// A copy with every span set to [`Span::NONE`].
    pub fn strip_spans(&self) -> TypstDoc {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        let mut blocks: Vec<&mut Block> = doc.blocks.iter_mut().collect();
        let mut inlines: Vec<&mut Inline> = Vec::new();
        loop {
            if let Some(block) = blocks.pop() {
                let children = block_children(block);
                for span in children.spans {
                    *span = Span::NONE;
                }
                blocks.extend(children.blocks.into_iter().flatten());
                inlines.extend(children.inlines.into_iter().flatten());
            } else if let Some(inline) = inlines.pop() {
                inline.span = Span::NONE;
                match &mut inline.kind {
                    InlineKind::Block(block) => blocks.push(block),
                    kind => inlines.extend(inline_children(kind).into_iter().flatten()),
                }
            } else {
                break;
            }
        }
        doc
    }
}

/// Frees the tree without recursion, since its depth is up to the input.
impl Drop for TypstDoc {
    fn drop(&mut self) {
        let mut blocks = std::mem::take(&mut self.blocks);
        let mut inlines: Vec<Inline> = Vec::new();
        loop {
            if let Some(mut block) = blocks.pop() {
                let children = block_children(&mut block);
                for list in children.blocks {
                    blocks.append(list);
                }
                for list in children.inlines {
                    inlines.append(list);
                }
            } else if let Some(mut inline) = inlines.pop() {
                if let InlineKind::Block(block) = &mut inline.kind {
                    let kind = std::mem::replace(&mut block.kind, BlockKind::HorizontalRule);
                    blocks.push(kind.into());
                } else if let Some(children) = inline_children(&mut inline.kind) {
                    inlines.append(children);
                }
            } else {
                break;
            }
        }
    }
}
