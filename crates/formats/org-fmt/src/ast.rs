//! Org-mode AST types.
//!
//! Names follow the [Org Syntax](https://orgmode.org/worg/org-syntax.html)
//! document. Every node carries the byte range of the whole construct,
//! delimiters included, in the original input.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Org-mode document: headings and the elements between them, flat
/// and in source order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrgDoc {
    pub blocks: Vec<Block>,
}

impl OrgDoc {
    /// The `#+KEY: value` lines about the whole document: any key before the
    /// first content, and further down those that [`is_document_keyword`].
    pub fn metadata(&self) -> impl Iterator<Item = (&str, &str)> {
        let mut in_head = true;
        self.blocks.iter().filter_map(move |block| {
            in_head &= block.may_precede_metadata();
            match block {
                Block::Keyword { key, value, .. } if in_head || is_document_keyword(key) => {
                    Some((key.as_str(), value.as_str()))
                }
                _ => None,
            }
        })
    }

    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        OrgDoc {
            blocks: self.blocks.iter().map(Block::strip_spans).collect(),
        }
    }
}

/// Whether Org reads `#+KEY:` as being about the document wherever it is, as it
/// does its export options (`org-export-options-alist` and the back ends').
/// Other keywords, such as `#+TOC:`, mean something where they are.
pub fn is_document_keyword(key: &str) -> bool {
    [
        "TITLE",
        "AUTHOR",
        "DATE",
        "EMAIL",
        "LANGUAGE",
        "SUBTITLE",
        "DESCRIPTION",
        "KEYWORDS",
        "OPTIONS",
        "CREATOR",
        "SELECT_TAGS",
        "EXCLUDE_TAGS",
        "EXPORT_FILE_NAME",
        "BIBLIOGRAPHY",
        "CITE_EXPORT",
        "FILETAGS",
    ]
    .iter()
    .any(|k| key.eq_ignore_ascii_case(k))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Ordered,
    Unordered,
    Descriptive,
}

/// Checkbox state for a list item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckboxState {
    /// `[ ]`
    Unchecked,
    /// `[X]`
    Checked,
    /// `[-]`
    Partial,
}

/// How a math fragment is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathDelimiter {
    /// `$x$`
    Dollar,
    /// `$$x$$`
    DoubleDollar,
    /// `\(x\)`
    Paren,
    /// `\[x\]`
    Bracket,
}

impl MathDelimiter {
    pub fn is_display(self) -> bool {
        matches!(self, MathDelimiter::DoubleDollar | MathDelimiter::Bracket)
    }
}

/// Which of Org's link syntaxes was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkForm {
    /// `[[url]]` or `[[url][description]]`
    Bracket,
    /// `https://example.com`
    Plain,
    /// `<https://example.com>`
    Angle,
    /// Text that repeats a radio target; `url` is the target's text. The parsers
    /// leave these as text, see [`OrgDoc::resolve_radio_links`].
    Radio,
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// The heading line only; its planning line and property drawer are the
    /// blocks that follow.
    Heading {
        level: usize,
        todo: Option<String>,
        priority: Option<String>,
        /// Has the `COMMENT` marker.
        commented: bool,
        tags: Vec<String>,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `SCHEDULED: <…> DEADLINE: <…> CLOSED: […]`, as `(keyword, timestamp)`.
    Planning {
        entries: Vec<(String, String)>,
        span: Span,
    },
    PropertyDrawer {
        properties: Vec<(String, String)>,
        span: Span,
    },
    /// `:NAME:` … `:END:`
    Drawer {
        name: String,
        children: Vec<Block>,
        span: Span,
    },
    /// `#+begin_NAME` … `#+end_NAME` holding elements: quote, center, and any
    /// special block.
    GreaterBlock {
        name: String,
        parameters: Option<String>,
        children: Vec<Block>,
        span: Span,
    },
    /// `#+begin: ARGUMENTS` … `#+end:`
    DynamicBlock {
        arguments: String,
        children: Vec<Block>,
        span: Span,
    },
    /// `#+begin_src`
    CodeBlock {
        language: Option<String>,
        /// Switches and header arguments, verbatim.
        header_args: Option<String>,
        content: String,
        span: Span,
    },
    /// `#+begin_example`
    Example {
        parameters: Option<String>,
        content: String,
        span: Span,
    },
    /// `#+begin_export FORMAT`
    RawBlock {
        format: String,
        /// Anything after the format, which Org ignores.
        parameters: Option<String>,
        content: String,
        span: Span,
    },
    /// `#+begin_comment`
    CommentBlock {
        parameters: Option<String>,
        content: String,
        span: Span,
    },
    /// `#+begin_verse`
    Verse {
        parameters: Option<String>,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Consecutive `: text` lines.
    FixedWidth {
        content: String,
        span: Span,
    },
    /// Consecutive `# text` lines.
    Comment {
        content: String,
        span: Span,
    },
    /// `\begin{NAME}` … `\end{NAME}`, both lines included.
    LatexEnvironment {
        source: String,
        span: Span,
    },
    HorizontalRule {
        span: Span,
    },
    /// `#+KEY: value`, with the key as written.
    Keyword {
        key: String,
        value: String,
        span: Span,
    },
    /// `#+CALL: value`, a Babel call.
    CallLine {
        value: String,
        span: Span,
    },
    /// `CLOCK: value`
    Clock {
        value: String,
        span: Span,
    },
    /// `%%(sexp)`, verbatim.
    DiarySexp {
        value: String,
        span: Span,
    },
    List {
        /// Decided by the first item, as in Org.
        kind: ListKind,
        /// Columns from the start of what the list is directly in: the bullet
        /// of a list item, the opening line of a block, or the margin. At least
        /// 1 in a list item and for `*` bullets. Of two lists next to each
        /// other in an item or footnote, the second must have less, since that
        /// is all that separates them.
        indent: usize,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        /// `#+TBLFM:` values.
        formulas: Vec<String>,
        span: Span,
    },
    /// A table.el table, verbatim.
    TableEl {
        source: String,
        span: Span,
    },
    /// `[fn:label] …` at the start of a line.
    FootnoteDef {
        label: String,
        children: Vec<Block>,
        span: Span,
    },
    /// An element with affiliated keywords (`#+CAPTION:`, `#+NAME:`,
    /// `#+ATTR_X:`, …) directly above it.
    Affiliated {
        keywords: Vec<AffiliatedKeyword>,
        block: Box<Block>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum AffiliatedKeyword {
    /// `#+CAPTION[short]: inlines`
    Caption {
        short: Option<String>,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `#+KEY[option]: value`
    Keyword {
        key: String,
        option: Option<String>,
        value: String,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    /// `-`, `+`, `*`, `1.` or `1)`.
    pub bullet: String,
    /// The `N` of a `[@N]` cookie.
    pub counter: Option<String>,
    pub checkbox: Option<CheckboxState>,
    /// The part before ` :: `.
    pub tag: Option<Vec<Inline>>,
    pub children: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableRow {
    Cells {
        cells: Vec<TableCell>,
        span: Span,
    },
    /// `|---+---|`. `text` holds the row when it has anything but rule
    /// characters in it.
    Rule {
        text: Option<String>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

/// Inline object.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text {
        text: String,
        span: Span,
    },
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    Underline(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    /// `~code~`, or `=verbatim=` when `verbatim` is set.
    Code {
        content: String,
        verbatim: bool,
        span: Span,
    },
    /// `children` is empty when the link has no description.
    Link {
        url: String,
        form: LinkForm,
        children: Vec<Inline>,
        span: Span,
    },
    LineBreak {
        span: Span,
    },
    SoftBreak {
        span: Span,
    },
    /// `^{…}`, or `^…` when not `braced`.
    Superscript {
        children: Vec<Inline>,
        braced: bool,
        span: Span,
    },
    /// `_{…}`, or `_…` when not `braced`.
    Subscript {
        children: Vec<Inline>,
        braced: bool,
        span: Span,
    },
    FootnoteRef {
        label: String,
        span: Span,
    },
    /// `[fn:label:…]`, or `[fn::…]` with an empty label.
    FootnoteDefinition {
        label: String,
        children: Vec<Inline>,
        span: Span,
    },
    MathInline {
        source: String,
        delimiter: MathDelimiter,
        span: Span,
    },
    /// A LaTeX command that is not an Org entity: `\name[…]{…}`, verbatim.
    LatexMacro {
        source: String,
        span: Span,
    },
    /// `\name`, or `\name{}` when `braces` is set.
    Entity {
        name: String,
        braces: bool,
        span: Span,
    },
    /// `<value>` or `[value]`; `end` is the second half of a `--` range.
    /// [`TimestampParts`](crate::TimestampParts) takes a value apart.
    Timestamp {
        active: bool,
        value: String,
        end: Option<String>,
        span: Span,
    },
    /// `@@backend:value@@`
    ExportSnippet {
        backend: String,
        value: String,
        span: Span,
    },
    /// `{{{name(arguments)}}}`
    Macro {
        name: String,
        arguments: Option<String>,
        span: Span,
    },
    /// `[1/2]` or `[50%]`, without the brackets.
    StatisticsCookie {
        value: String,
        span: Span,
    },
    /// `<<value>>`
    Target {
        value: String,
        span: Span,
    },
    /// `<<<value>>>`
    RadioTarget {
        children: Vec<Inline>,
        span: Span,
    },
    /// `[cite/style:body]`, with the body verbatim.
    /// [`CitationParts`](crate::CitationParts) takes it apart.
    Citation {
        style: Option<String>,
        body: String,
        span: Span,
    },
    /// `src_lang[header_args]{source}`
    SourceInline {
        language: String,
        header_args: Option<String>,
        source: String,
        span: Span,
    },
    /// `call_name[…](…)[…]`, verbatim.
    BabelCall {
        source: String,
        span: Span,
    },
}

fn strip_inlines(inlines: &[Inline]) -> Vec<Inline> {
    inlines.iter().map(Inline::strip_spans).collect()
}

fn strip_blocks(blocks: &[Block]) -> Vec<Block> {
    blocks.iter().map(Block::strip_spans).collect()
}

impl Block {
    /// Whether keywords after this can still be the head of the document.
    pub(crate) fn may_precede_metadata(&self) -> bool {
        matches!(
            self,
            Block::Keyword { .. } | Block::PropertyDrawer { .. } | Block::Comment { .. }
        )
    }

    /// The blocks directly inside, for blocks that hold any.
    pub(crate) fn children_mut(&mut self) -> Option<&mut Vec<Block>> {
        match self {
            Block::Drawer { children, .. }
            | Block::GreaterBlock { children, .. }
            | Block::DynamicBlock { children, .. }
            | Block::FootnoteDef { children, .. } => Some(children),
            _ => None,
        }
    }

    /// The inline objects directly inside, for blocks that hold any.
    pub(crate) fn inlines_mut(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Block::Paragraph { inlines, .. }
            | Block::Heading { inlines, .. }
            | Block::Verse { inlines, .. } => Some(inlines),
            _ => None,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::Planning { span, .. }
            | Block::PropertyDrawer { span, .. }
            | Block::Drawer { span, .. }
            | Block::GreaterBlock { span, .. }
            | Block::DynamicBlock { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Example { span, .. }
            | Block::RawBlock { span, .. }
            | Block::CommentBlock { span, .. }
            | Block::Verse { span, .. }
            | Block::FixedWidth { span, .. }
            | Block::Comment { span, .. }
            | Block::LatexEnvironment { span, .. }
            | Block::HorizontalRule { span }
            | Block::Keyword { span, .. }
            | Block::CallLine { span, .. }
            | Block::Clock { span, .. }
            | Block::DiarySexp { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::TableEl { span, .. }
            | Block::FootnoteDef { span, .. }
            | Block::Affiliated { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::Planning { span, .. }
            | Block::PropertyDrawer { span, .. }
            | Block::Drawer { span, .. }
            | Block::GreaterBlock { span, .. }
            | Block::DynamicBlock { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Example { span, .. }
            | Block::RawBlock { span, .. }
            | Block::CommentBlock { span, .. }
            | Block::Verse { span, .. }
            | Block::FixedWidth { span, .. }
            | Block::Comment { span, .. }
            | Block::LatexEnvironment { span, .. }
            | Block::HorizontalRule { span }
            | Block::Keyword { span, .. }
            | Block::CallLine { span, .. }
            | Block::Clock { span, .. }
            | Block::DiarySexp { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::TableEl { span, .. }
            | Block::FootnoteDef { span, .. }
            | Block::Affiliated { span, .. } => span,
        }
    }

    pub fn strip_spans(&self) -> Self {
        let mut block = self.clone();
        *block.span_mut() = Span::NONE;
        if let Some(inlines) = block.inlines_mut() {
            *inlines = strip_inlines(inlines);
        }
        if let Some(children) = block.children_mut() {
            *children = strip_blocks(children);
        }
        match &mut block {
            Block::List { items, .. } => {
                for item in items {
                    item.span = Span::NONE;
                    item.tag = item.tag.as_deref().map(strip_inlines);
                    item.children = strip_blocks(&item.children);
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    match row {
                        TableRow::Rule { span, .. } => *span = Span::NONE,
                        TableRow::Cells { cells, span } => {
                            *span = Span::NONE;
                            for cell in cells {
                                cell.span = Span::NONE;
                                cell.inlines = strip_inlines(&cell.inlines);
                            }
                        }
                    }
                }
            }
            Block::Affiliated {
                keywords, block, ..
            } => {
                for keyword in keywords {
                    match keyword {
                        AffiliatedKeyword::Caption { inlines, span, .. } => {
                            *span = Span::NONE;
                            *inlines = strip_inlines(inlines);
                        }
                        AffiliatedKeyword::Keyword { span, .. } => *span = Span::NONE,
                    }
                }
                **block = block.strip_spans();
            }
            _ => {}
        }
        block
    }
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Bold(_, span)
            | Inline::Italic(_, span)
            | Inline::Underline(_, span)
            | Inline::Strikethrough(_, span)
            | Inline::Text { span, .. }
            | Inline::Code { span, .. }
            | Inline::Link { span, .. }
            | Inline::LineBreak { span }
            | Inline::SoftBreak { span }
            | Inline::Superscript { span, .. }
            | Inline::Subscript { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::FootnoteDefinition { span, .. }
            | Inline::MathInline { span, .. }
            | Inline::LatexMacro { span, .. }
            | Inline::Entity { span, .. }
            | Inline::Timestamp { span, .. }
            | Inline::ExportSnippet { span, .. }
            | Inline::Macro { span, .. }
            | Inline::StatisticsCookie { span, .. }
            | Inline::Target { span, .. }
            | Inline::RadioTarget { span, .. }
            | Inline::Citation { span, .. }
            | Inline::SourceInline { span, .. }
            | Inline::BabelCall { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Inline::Bold(_, span)
            | Inline::Italic(_, span)
            | Inline::Underline(_, span)
            | Inline::Strikethrough(_, span)
            | Inline::Text { span, .. }
            | Inline::Code { span, .. }
            | Inline::Link { span, .. }
            | Inline::LineBreak { span }
            | Inline::SoftBreak { span }
            | Inline::Superscript { span, .. }
            | Inline::Subscript { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::FootnoteDefinition { span, .. }
            | Inline::MathInline { span, .. }
            | Inline::LatexMacro { span, .. }
            | Inline::Entity { span, .. }
            | Inline::Timestamp { span, .. }
            | Inline::ExportSnippet { span, .. }
            | Inline::Macro { span, .. }
            | Inline::StatisticsCookie { span, .. }
            | Inline::Target { span, .. }
            | Inline::RadioTarget { span, .. }
            | Inline::Citation { span, .. }
            | Inline::SourceInline { span, .. }
            | Inline::BabelCall { span, .. } => span,
        }
    }

    /// The objects directly inside, for objects that hold any.
    pub(crate) fn children_mut(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Link { children, .. }
            | Inline::Superscript { children, .. }
            | Inline::Subscript { children, .. }
            | Inline::FootnoteDefinition { children, .. }
            | Inline::RadioTarget { children, .. } => Some(children),
            _ => None,
        }
    }

    pub fn strip_spans(&self) -> Self {
        let mut inline = self.clone();
        *inline.span_mut() = Span::NONE;
        if let Some(children) = inline.children_mut() {
            *children = strip_inlines(children);
        }
        inline
    }
}
