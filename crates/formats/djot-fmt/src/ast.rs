//! AST types for Djot documents.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// Attributes from one or more stacked `{...}` specifiers.
///
/// `class=` and `id=` keys are folded into `classes` and `id`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Attr {
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub kv: Vec<(String, String)>,
    /// `% ... %` comments, with whitespace runs collapsed.
    pub comments: Vec<String>,
}

impl Attr {
    pub fn is_empty(&self) -> bool {
        !self.has_attributes() && self.comments.is_empty()
    }

    /// Whether anything other than comments is present.
    pub fn has_attributes(&self) -> bool {
        self.id.is_some() || !self.classes.is_empty() || !self.kv.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.kv
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn set(&mut self, key: String, value: String) {
        match key.as_str() {
            "id" => self.id = Some(value),
            "class" => self
                .classes
                .extend(value.split_whitespace().map(str::to_string)),
            _ => match self.kv.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = value,
                None => self.kv.push((key, value)),
            },
        }
    }

    /// Stack `later` on top: classes accumulate, everything else is overridden.
    pub(crate) fn merge(&mut self, later: Attr) {
        if later.id.is_some() {
            self.id = later.id;
        }
        self.classes.extend(later.classes);
        for (k, v) in later.kv {
            self.set(k, v);
        }
        self.comments.extend(later.comments);
    }
}

/// A document: its top-level blocks in source order.
///
/// Footnote and link reference definitions are blocks like any other, because
/// where they stand is part of the source. [`crate::References`] indexes them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DjotDoc {
    pub blocks: Vec<Block>,
}

impl DjotDoc {
    pub fn strip_spans(&self) -> DjotDoc {
        let mut doc = self.clone();
        clear_blocks(&mut doc.blocks);
        doc
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        attr: Attr,
        span: Span,
    },
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        attr: Attr,
        span: Span,
    },
    Blockquote {
        blocks: Vec<Block>,
        attr: Attr,
        span: Span,
    },
    List {
        kind: ListKind,
        items: Vec<ListItem>,
        tight: bool,
        attr: Attr,
        span: Span,
    },
    CodeBlock {
        language: Option<String>,
        /// Every line, including the last, ends in `\n`.
        content: String,
        fence: Fence,
        attr: Attr,
        span: Span,
    },
    RawBlock {
        format: String,
        /// Every line, including the last, ends in `\n`.
        content: String,
        fence: Fence,
        attr: Attr,
        span: Span,
    },
    Div {
        /// The class written after the fence; classes from a preceding
        /// attribute line are in `attr`.
        class: Option<String>,
        /// Length of the opening fence. A closing fence ends every open div
        /// whose fence is no longer than it, so nested divs differ in this.
        colons: usize,
        blocks: Vec<Block>,
        attr: Attr,
        span: Span,
    },
    Table {
        caption: Option<Vec<Inline>>,
        /// Alignments from a separator line that precedes the first row.
        alignments: Vec<Alignment>,
        rows: Vec<TableRow>,
        attr: Attr,
        span: Span,
    },
    ThematicBreak {
        marker: ThematicMarker,
        attr: Attr,
        span: Span,
    },
    DefinitionList {
        items: Vec<DefItem>,
        attr: Attr,
        span: Span,
    },
    FootnoteDef(FootnoteDef),
    LinkDef(LinkDef),
    /// An attribute line that no block follows directly, typically a comment.
    Attributes {
        attr: Attr,
        span: Span,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceMarker {
    Backtick,
    Tilde,
}

/// The fence of a code or raw block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fence {
    pub marker: FenceMarker,
    pub len: usize,
}

impl Default for Fence {
    fn default() -> Self {
        Fence {
            marker: FenceMarker::Backtick,
            len: 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThematicMarker {
    #[default]
    Star,
    Dash,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ListKind {
    Bullet(BulletStyle),
    Ordered {
        style: OrderedStyle,
        delimiter: OrderedDelimiter,
        start: u32,
    },
    Task(BulletStyle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulletStyle {
    Dash,
    Star,
    Plus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderedStyle {
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderedDelimiter {
    Period,
    Paren,
    Enclosed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub blocks: Vec<Block>,
    pub checked: Option<bool>,
    /// The number written on the marker of an ordered item, if it is not the
    /// list's `start` plus the item's index. It has no meaning in Djot.
    pub number: Option<u32>,
    /// Whether a blank line that makes the list loose precedes this item.
    pub blank_before: bool,
    /// Indices into `blocks` that a blank line making the list loose precedes.
    ///
    /// A loose list in which no item records any blank line is written with
    /// blank lines everywhere they fit.
    pub blank_lines: Vec<usize>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DefItem {
    pub term: Vec<Inline>,
    pub term_attr: Attr,
    pub definitions: Vec<Block>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    /// Alignments from the separator line below this row, which makes it a
    /// header and governs the rows that follow.
    pub separator: Option<Vec<Alignment>>,
    pub span: Span,
}

impl TableRow {
    pub fn is_header(&self) -> bool {
        self.separator.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    /// Derived from the governing separator line, which is what gets written.
    pub alignment: Alignment,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    Left,
    Right,
    Center,
    #[default]
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteKind {
    Single,
    Double,
}

/// Punctuation that Djot replaces with a typographic character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartPunct {
    LeftSingleQuote,
    RightSingleQuote,
    LeftDoubleQuote,
    RightDoubleQuote,
    Ellipsis,
    EnDash,
    EmDash,
}

impl SmartPunct {
    pub fn as_char(self) -> char {
        match self {
            SmartPunct::LeftSingleQuote => '\u{2018}',
            SmartPunct::RightSingleQuote => '\u{2019}',
            SmartPunct::LeftDoubleQuote => '\u{201c}',
            SmartPunct::RightDoubleQuote => '\u{201d}',
            SmartPunct::Ellipsis => '\u{2026}',
            SmartPunct::EnDash => '\u{2013}',
            SmartPunct::EmDash => '\u{2014}',
        }
    }

    /// The Djot source, with `{`/`}` direction markers if `braced`.
    pub fn source(self, braced: bool) -> &'static str {
        match (self, braced) {
            (SmartPunct::LeftSingleQuote, _) => "{'",
            (SmartPunct::RightSingleQuote, false) => "'",
            (SmartPunct::RightSingleQuote, true) => "'}",
            (SmartPunct::LeftDoubleQuote, false) => "\"",
            (SmartPunct::LeftDoubleQuote, true) => "{\"",
            (SmartPunct::RightDoubleQuote, _) => "\"}",
            (SmartPunct::Ellipsis, _) => "...",
            (SmartPunct::EnDash, _) => "--",
            (SmartPunct::EmDash, _) => "---",
        }
    }
}

/// Where a link or image points.
///
/// Whether a reference is defined is not a syntactic matter in Djot, so
/// references stay as written; [`crate::References::resolve`] looks them up.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// `[text](url)`
    Url(String),
    /// `[text][label]`
    Reference(String),
    /// `[label][]`; holds the plain text of the link content.
    Collapsed(String),
}

/// `braced` fields record the `{_..._}` spelling of a delimiter pair.
#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text {
        content: String,
        span: Span,
    },
    SoftBreak {
        span: Span,
    },
    HardBreak {
        span: Span,
    },
    NonBreakingSpace {
        span: Span,
    },
    /// Quote marks appear here only when they have no partner.
    SmartPunct {
        kind: SmartPunct,
        braced: bool,
        span: Span,
    },
    Emphasis {
        inlines: Vec<Inline>,
        braced: bool,
        attr: Attr,
        span: Span,
    },
    Strong {
        inlines: Vec<Inline>,
        braced: bool,
        attr: Attr,
        span: Span,
    },
    Delete {
        inlines: Vec<Inline>,
        attr: Attr,
        span: Span,
    },
    Insert {
        inlines: Vec<Inline>,
        attr: Attr,
        span: Span,
    },
    Highlight {
        inlines: Vec<Inline>,
        attr: Attr,
        span: Span,
    },
    Subscript {
        inlines: Vec<Inline>,
        braced: bool,
        attr: Attr,
        span: Span,
    },
    Superscript {
        inlines: Vec<Inline>,
        braced: bool,
        attr: Attr,
        span: Span,
    },
    Quoted {
        kind: QuoteKind,
        inlines: Vec<Inline>,
        braced: bool,
        attr: Attr,
        span: Span,
    },
    Verbatim {
        content: String,
        attr: Attr,
        span: Span,
    },
    MathInline {
        content: String,
        attr: Attr,
        span: Span,
    },
    MathDisplay {
        content: String,
        attr: Attr,
        span: Span,
    },
    RawInline {
        format: String,
        content: String,
        attr: Attr,
        span: Span,
    },
    Link {
        inlines: Vec<Inline>,
        target: LinkTarget,
        attr: Attr,
        span: Span,
    },
    Image {
        inlines: Vec<Inline>,
        target: LinkTarget,
        attr: Attr,
        span: Span,
    },
    Span {
        inlines: Vec<Inline>,
        /// `word{.a}` rather than `[word]{.a}`.
        bare: bool,
        attr: Attr,
        span: Span,
    },
    FootnoteRef {
        label: String,
        attr: Attr,
        span: Span,
    },
    Symbol {
        name: String,
        attr: Attr,
        span: Span,
    },
    Autolink {
        url: String,
        is_email: bool,
        attr: Attr,
        span: Span,
    },
    /// An attribute specifier attached to nothing, typically a comment.
    Attributes {
        attr: Attr,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FootnoteDef {
    pub label: String,
    pub blocks: Vec<Block>,
    pub attr: Attr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkDef {
    pub label: String,
    pub url: String,
    pub attr: Attr,
    pub span: Span,
}

fn clear_blocks(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, span, .. } | Block::Heading { inlines, span, .. } => {
                clear_inlines(inlines);
                *span = Span::NONE;
            }
            Block::Blockquote { blocks, span, .. }
            | Block::Div { blocks, span, .. }
            | Block::FootnoteDef(FootnoteDef { blocks, span, .. }) => {
                clear_blocks(blocks);
                *span = Span::NONE;
            }
            Block::List { items, span, .. } => {
                for item in items {
                    clear_blocks(&mut item.blocks);
                    item.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::Table {
                caption,
                rows,
                span,
                ..
            } => {
                if let Some(caption) = caption {
                    clear_inlines(caption);
                }
                for row in rows {
                    for cell in &mut row.cells {
                        clear_inlines(&mut cell.inlines);
                        cell.span = Span::NONE;
                    }
                    row.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::DefinitionList { items, span, .. } => {
                for item in items {
                    clear_inlines(&mut item.term);
                    clear_blocks(&mut item.definitions);
                    item.span = Span::NONE;
                }
                *span = Span::NONE;
            }
            Block::CodeBlock { span, .. }
            | Block::RawBlock { span, .. }
            | Block::ThematicBreak { span, .. }
            | Block::LinkDef(LinkDef { span, .. })
            | Block::Attributes { span, .. } => *span = Span::NONE,
        }
    }
}

fn clear_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Emphasis { inlines, span, .. }
            | Inline::Strong { inlines, span, .. }
            | Inline::Delete { inlines, span, .. }
            | Inline::Insert { inlines, span, .. }
            | Inline::Highlight { inlines, span, .. }
            | Inline::Subscript { inlines, span, .. }
            | Inline::Superscript { inlines, span, .. }
            | Inline::Quoted { inlines, span, .. }
            | Inline::Link { inlines, span, .. }
            | Inline::Image { inlines, span, .. }
            | Inline::Span { inlines, span, .. } => {
                clear_inlines(inlines);
                *span = Span::NONE;
            }
            Inline::Text { span, .. }
            | Inline::SoftBreak { span }
            | Inline::HardBreak { span }
            | Inline::NonBreakingSpace { span }
            | Inline::SmartPunct { span, .. }
            | Inline::Verbatim { span, .. }
            | Inline::MathInline { span, .. }
            | Inline::MathDisplay { span, .. }
            | Inline::RawInline { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::Symbol { span, .. }
            | Inline::Autolink { span, .. }
            | Inline::Attributes { span, .. } => *span = Span::NONE,
        }
    }
}
