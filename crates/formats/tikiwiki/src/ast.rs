//! TikiWiki AST types.
//!
//! Spans are byte ranges into the original input and cover the whole
//! construct, delimiters included. Nesting (lists, containers) never exceeds
//! [`MAX_DEPTH`] in a parsed document, so walking a parsed tree recursively is
//! safe.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// Deepest list or container nesting the parser builds. A line that would go
/// deeper is kept as text, with a diagnostic.
pub const MAX_DEPTH: usize = 100;

/// Plugin parameters in source order. A parameter list that is not made of
/// `name=value` pairs is kept whole as one entry with an empty name.
pub type Params = Vec<(String, String)>;

/// A parsed TikiWiki document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TikiwikiDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// The `+`/`-` after a heading or list marker: the section it controls can be
/// folded, and starts open or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    Open,
    Closed,
}

/// Automatic heading numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeadingNumbering {
    #[default]
    None,
    /// `!#`
    Numbered,
    /// `!#)`: numbered, and the counters start over.
    Restart,
}

/// What separates a table row from the one before it. Tiki has both, as two
/// settings of `feature_wiki_tables`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowDelimiter {
    #[default]
    Newline,
    /// `||`. Also what the first row of every table has.
    Pipes,
}

/// Plugins whose body is wiki markup made of blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    Div,
    Center,
    Box,
}

impl ContainerKind {
    pub fn plugin_name(self) -> &'static str {
        match self {
            ContainerKind::Div => "DIV",
            ContainerKind::Center => "CENTER",
            ContainerKind::Box => "BOX",
        }
    }

    pub fn from_plugin_name(name: &str) -> Option<Self> {
        match name {
            "DIV" => Some(ContainerKind::Div),
            "CENTER" => Some(ContainerKind::Center),
            "BOX" => Some(ContainerKind::Box),
            _ => None,
        }
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `! Title` to `!!!!!! Title`.
    Heading {
        level: u8,
        fold: Option<Fold>,
        numbering: HeadingNumbering,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `-=Title=-` alone on a line.
    TitleBar {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `{CODE(params)}...{CODE}`. `content` is without the line break after
    /// the opening tag and the one before the closing tag.
    ///
    /// A plugin or `~np~` that is opened or closed in it, but not both, would
    /// move the end of the block, so such code is written as `~pp~`.
    CodeBlock {
        params: Params,
        content: String,
        span: Span,
    },
    /// `~pp~...~/pp~`, or `~pre~...~/pre~` when `wiki` is set, in which case
    /// `content` is markup that Tiki still interprets.
    Preformatted {
        wiki: bool,
        content: String,
        span: Span,
    },
    /// `{QUOTE(params)}...{QUOTE}`
    Blockquote {
        params: Params,
        blocks: Vec<Block>,
        span: Span,
    },
    /// `{DIV(params)}...{DIV}` and the like.
    Container {
        kind: ContainerKind,
        params: Params,
        blocks: Vec<Block>,
        span: Span,
    },
    List {
        ordered: bool,
        items: Vec<ListItem>,
        span: Span,
    },
    /// Consecutive `;term:description` lines.
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        span: Span,
    },
    /// A line starting with `---`; `width` is the number of dashes.
    HorizontalRule {
        width: usize,
        span: Span,
    },
    /// `...page...` alone on a line.
    PageBreak {
        span: Span,
    },
}

/// A list item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListItem {
    /// No line of its own: it exists because a list started more than one
    /// level deep (`** x` with no `*` line above it).
    pub implicit: bool,
    pub fold: Option<Fold>,
    pub inlines: Vec<Inline>,
    /// Nested lists, and a paragraph for each `+` continuation line.
    pub children: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionItem {
    pub term: Vec<Inline>,
    pub desc: Vec<Inline>,
    pub span: Span,
}

/// A table row. In a row with fewer cells than the widest one, the last cell
/// spans the remaining columns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableRow {
    pub delimiter: RowDelimiter,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Literal text. Escapes (`[[`, `~95~`) are already resolved.
    Text(String, Span),
    /// A line break in the source that is not a paragraph break.
    SoftBreak {
        span: Span,
    },
    /// `%%%`
    LineBreak {
        span: Span,
    },
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    Underline(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    /// `{SUP()}...{SUP}`
    Superscript(Vec<Inline>, Span),
    /// `{SUB()}...{SUB}`
    Subscript(Vec<Inline>, Span),
    /// `^...^`
    Box(Vec<Inline>, Span),
    /// `::...::`
    Center(Vec<Inline>, Span),
    /// `~~foreground,background:...~~`. An empty foreground is unset.
    Color {
        foreground: String,
        background: Option<String>,
        children: Vec<Inline>,
        span: Span,
    },
    /// `-+...+-`, or `{MONO()}...{MONO}` with nothing but text in it, which is
    /// also possible right after another character.
    Code(String, Span),
    /// `[url|label|relation]`. No `children` means no label was written.
    Link {
        url: String,
        children: Vec<Inline>,
        relation: Option<String>,
        span: Span,
    },
    /// `(relation(page|#anchor|label))`. No `children` means no label was
    /// written.
    WikiLink {
        page: String,
        /// Without the `#`.
        anchor: Option<String>,
        relation: Option<String>,
        children: Vec<Inline>,
        span: Span,
    },
    /// `{img src=... alt=...}`; `params` has the other parameters.
    Image {
        url: String,
        alt: String,
        params: Params,
        span: Span,
    },
    /// `~np~...~/np~`
    Nowiki(String, Span),
    /// `~pp~` or `~pre~` inside a line; see [`Block::Preformatted`].
    Preformatted {
        wiki: bool,
        content: String,
        span: Span,
    },
    /// `~tc~...~/tc~`, or `~hc~...~/hc~` when `html` is set.
    Comment {
        html: bool,
        content: String,
        span: Span,
    },
    /// `~hs~`, `~169~`, `&nbsp;`: a character written by name or number.
    /// `source` is the reference as written.
    CharRef {
        source: String,
        ch: char,
        span: Span,
    },
    /// Any other plugin, uninterpreted: `{NAME(args)}body{NAME}`,
    /// `{NAME(args) /}` or, when `name` has lowercase letters, `{name args}`.
    ///
    /// It is written as it is. To read back the same, plugins opened in
    /// `body` have to be closed in it.
    Plugin {
        name: String,
        args: String,
        body: Option<String>,
        span: Span,
    },
}

impl TikiwikiDoc {
    pub fn strip_spans(mut self) -> Self {
        self.map_spans(&mut |_| Span::NONE);
        self
    }

    /// Replace every span in the document.
    pub fn map_spans(&mut self, f: &mut dyn FnMut(Span) -> Span) {
        self.span = f(self.span);
        blocks_spans(&mut self.blocks, f);
    }
}

type SpanFn<'f> = &'f mut dyn FnMut(Span) -> Span;

fn blocks_spans(blocks: &mut [Block], f: SpanFn<'_>) {
    for b in blocks {
        b.map_spans(f);
    }
}

fn inlines_spans(inlines: &mut [Inline], f: SpanFn<'_>) {
    for i in inlines {
        i.map_spans(f);
    }
}

impl Block {
    pub fn strip_spans(mut self) -> Self {
        self.map_spans(&mut |_| Span::NONE);
        self
    }

    fn map_spans(&mut self, f: SpanFn<'_>) {
        match self {
            Block::Paragraph { inlines, span }
            | Block::Heading { inlines, span, .. }
            | Block::TitleBar { inlines, span } => {
                *span = f(*span);
                inlines_spans(inlines, f);
            }
            Block::Blockquote { blocks, span, .. } | Block::Container { blocks, span, .. } => {
                *span = f(*span);
                blocks_spans(blocks, f);
            }
            Block::List { items, span, .. } => {
                *span = f(*span);
                for item in items {
                    item.span = f(item.span);
                    inlines_spans(&mut item.inlines, f);
                    blocks_spans(&mut item.children, f);
                }
            }
            Block::DefinitionList { items, span } => {
                *span = f(*span);
                for item in items {
                    item.span = f(item.span);
                    inlines_spans(&mut item.term, f);
                    inlines_spans(&mut item.desc, f);
                }
            }
            Block::Table { rows, span } => {
                *span = f(*span);
                for row in rows {
                    row.span = f(row.span);
                    for cell in &mut row.cells {
                        cell.span = f(cell.span);
                        inlines_spans(&mut cell.inlines, f);
                    }
                }
            }
            Block::CodeBlock { span, .. }
            | Block::Preformatted { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::PageBreak { span } => *span = f(*span),
        }
    }
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Nowiki(_, span)
            | Inline::Bold(_, span)
            | Inline::Italic(_, span)
            | Inline::Underline(_, span)
            | Inline::Strikethrough(_, span)
            | Inline::Superscript(_, span)
            | Inline::Subscript(_, span)
            | Inline::Box(_, span)
            | Inline::Center(_, span)
            | Inline::Color { span, .. }
            | Inline::Link { span, .. }
            | Inline::WikiLink { span, .. }
            | Inline::SoftBreak { span }
            | Inline::LineBreak { span }
            | Inline::Image { span, .. }
            | Inline::Preformatted { span, .. }
            | Inline::Comment { span, .. }
            | Inline::CharRef { span, .. }
            | Inline::Plugin { span, .. } => *span,
        }
    }

    pub fn strip_spans(mut self) -> Self {
        self.map_spans(&mut |_| Span::NONE);
        self
    }

    fn map_spans(&mut self, f: SpanFn<'_>) {
        match self {
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::Underline(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span)
            | Inline::Box(children, span)
            | Inline::Center(children, span)
            | Inline::Color { children, span, .. }
            | Inline::Link { children, span, .. }
            | Inline::WikiLink { children, span, .. } => {
                *span = f(*span);
                inlines_spans(children, f);
            }
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Nowiki(_, span)
            | Inline::SoftBreak { span }
            | Inline::LineBreak { span }
            | Inline::Image { span, .. }
            | Inline::Preformatted { span, .. }
            | Inline::Comment { span, .. }
            | Inline::CharRef { span, .. }
            | Inline::Plugin { span, .. } => *span = f(*span),
        }
    }
}

/// The highlighting language in the parameters of a `{CODE}` plugin. Tiki's
/// own parameter is `colors`; `lang` and `language` are accepted as well.
pub fn code_language(params: &Params) -> Option<&str> {
    params
        .iter()
        .find(|(k, _)| matches!(k.as_str(), "colors" | "lang" | "language"))
        .map(|(_, v)| v.as_str())
}

/// Collect the text of inlines, without markup. Links without a label
/// contribute their target.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    for inline in inlines {
        match inline {
            Inline::Link {
                children, url: t, ..
            }
            | Inline::WikiLink {
                children, page: t, ..
            } if children.is_empty() => text.push_str(t),
            Inline::Bold(c, _)
            | Inline::Italic(c, _)
            | Inline::Underline(c, _)
            | Inline::Strikethrough(c, _)
            | Inline::Superscript(c, _)
            | Inline::Subscript(c, _)
            | Inline::Box(c, _)
            | Inline::Center(c, _)
            | Inline::Color { children: c, .. }
            | Inline::Link { children: c, .. }
            | Inline::WikiLink { children: c, .. } => text.push_str(&collect_inline_text(c)),
            Inline::Text(s, _) | Inline::Code(s, _) | Inline::Nowiki(s, _) => text.push_str(s),
            Inline::Preformatted { content, .. } => text.push_str(content),
            Inline::Image { alt, .. } => text.push_str(alt),
            Inline::CharRef { ch, .. } => text.push(*ch),
            Inline::SoftBreak { .. } | Inline::LineBreak { .. } => text.push('\n'),
            Inline::Plugin { body, .. } => text.push_str(body.as_deref().unwrap_or_default()),
            Inline::Comment { .. } => {}
        }
    }
    text
}
