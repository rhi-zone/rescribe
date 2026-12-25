//! The reStructuredText syntax tree.
//!
//! The tree records what the source says, unresolved: a reference keeps its
//! name, a substitution keeps its name, and the definitions are blocks of their
//! own. [`crate::Targets`] resolves references for consumers that need URLs.

use rescribe_format_api::Span;
use std::borrow::Cow;

/// A parsed reStructuredText document.
///
/// Text borrows from the input wherever the source is contiguous and free of
/// escapes. Use [`RstDoc::into_owned`] for a `'static` tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RstDoc<'a> {
    pub blocks: Vec<Block<'a>>,
}

/// One `:name: value` option of a directive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectiveOption<'a> {
    pub name: Cow<'a, str>,
    pub value: Cow<'a, str>,
}

/// The name, argument and options of a directive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectiveHead<'a> {
    pub name: Cow<'a, str>,
    /// Empty when absent, and for directives whose argument is inline text
    /// (see [`Block::Directive::title`]).
    pub argument: Cow<'a, str>,
    pub options: Vec<DirectiveOption<'a>>,
}

impl DirectiveHead<'_> {
    pub fn option(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.value.as_ref())
    }
}

/// How a section title is adorned. The order in which adornments first appear
/// decides heading levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Adornment {
    pub marker: char,
    pub overline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnumStyle {
    /// `#.`
    Auto,
    Arabic,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnumFormat {
    /// `1.`
    Period,
    /// `(1)`
    Parens,
    /// `1)`
    RightParen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListMarker {
    Bullet(char),
    Enumerated {
        style: EnumStyle,
        format: EnumFormat,
        start: i64,
    },
}

impl ListMarker {
    pub fn is_ordered(self) -> bool {
        matches!(self, ListMarker::Enumerated { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiteralKind {
    /// Indented block after `::`.
    Indented,
    /// Unindented block after `::` whose lines share a leading punctuation mark.
    Quoted,
    /// Block starting with `>>> `.
    Doctest,
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block<'a> {
    Paragraph {
        inlines: Vec<Inline<'a>>,
        span: Span,
    },
    Heading {
        /// 1-based.
        level: i64,
        /// `None` lets the writer choose by level.
        adornment: Option<Adornment>,
        inlines: Vec<Inline<'a>>,
        span: Span,
    },
    /// A transition.
    HorizontalRule {
        marker: char,
        span: Span,
    },
    LiteralBlock {
        kind: LiteralKind,
        content: Cow<'a, str>,
        span: Span,
    },
    Blockquote {
        children: Vec<Block<'a>>,
        span: Span,
    },
    /// The `-- Name` line that closes a block quote.
    Attribution {
        inlines: Vec<Inline<'a>>,
        span: Span,
    },
    List {
        marker: ListMarker,
        items: Vec<ListItem<'a>>,
        span: Span,
    },
    DefinitionList {
        items: Vec<DefinitionItem<'a>>,
        span: Span,
    },
    FieldList {
        fields: Vec<Field<'a>>,
        span: Span,
    },
    OptionList {
        items: Vec<OptionItem<'a>>,
        span: Span,
    },
    LineBlock {
        lines: Vec<Line<'a>>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow<'a>>,
        span: Span,
    },
    FootnoteDef {
        /// `1`, `#`, `#name` or `*`.
        label: Cow<'a, str>,
        children: Vec<Block<'a>>,
        span: Span,
    },
    CitationDef {
        label: Cow<'a, str>,
        children: Vec<Block<'a>>,
        span: Span,
    },
    /// An explicit hyperlink target.
    Target(Target<'a>),
    SubstitutionDef {
        name: Cow<'a, str>,
        /// The embedded directive.
        children: Vec<Block<'a>>,
        span: Span,
    },
    /// A directive whose content is parsed as body elements.
    Directive {
        head: DirectiveHead<'a>,
        /// The argument, for directives that define it as inline text
        /// (`topic`, `rubric`, `table`, `replace`, ...).
        title: Vec<Inline<'a>>,
        children: Vec<Block<'a>>,
        span: Span,
    },
    /// A `parsed-literal` directive: inline markup in which line endings and
    /// spaces count.
    ParsedLiteral {
        head: DirectiveHead<'a>,
        inlines: Vec<Inline<'a>>,
        span: Span,
    },
    /// A directive whose content is not reStructuredText (`code`, `raw`,
    /// `math`, `csv-table`, ...), or an unknown directive.
    /// The argument of the latter keeps its line breaks.
    LiteralDirective {
        head: DirectiveHead<'a>,
        content: Cow<'a, str>,
        span: Span,
    },
    Comment {
        content: Cow<'a, str>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target<'a> {
    /// Empty for an anonymous target.
    pub name: Cow<'a, str>,
    /// Empty for an internal target. For an indirect target, the name of the
    /// target it refers to.
    pub url: Cow<'a, str>,
    pub indirect: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem<'a> {
    pub children: Vec<Block<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionItem<'a> {
    pub term: Vec<Inline<'a>>,
    pub classifiers: Vec<Vec<Inline<'a>>>,
    pub children: Vec<Block<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field<'a> {
    pub name: Vec<Inline<'a>>,
    pub children: Vec<Block<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionItem<'a> {
    /// Each option with its argument, as written: `-f FILE`, `--file=FILE`.
    pub options: Vec<Cow<'a, str>>,
    pub children: Vec<Block<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line<'a> {
    /// Columns of indentation after `| `.
    pub indent: usize,
    pub inlines: Vec<Inline<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow<'a> {
    pub cells: Vec<TableCell<'a>>,
    pub is_header: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell<'a> {
    pub children: Vec<Block<'a>>,
    pub colspan: usize,
    pub rowspan: usize,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkKind {
    /// `` `text <url>`_ ``, which also defines `text` as a target.
    Embedded,
    /// `` `text <url>`__ ``
    EmbeddedAnonymous,
    /// A bare URL or email address.
    Standalone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// `` name_ `` or `` `some name`_ ``
    Named,
    /// `` name__ `` or `` `some name`__ ``
    Anonymous,
    /// `` `text <name_>`_ ``, which also defines `text` as a target.
    Alias,
    /// `` `text <name_>`__ ``
    AnonymousAlias,
}

/// Inline element. reStructuredText has no nested inline markup, so the
/// children of a parsed element are text and soft breaks only.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline<'a> {
    Text(Cow<'a, str>, Span),
    /// A line ending inside a paragraph.
    SoftBreak(Span),
    Emphasis(Vec<Inline<'a>>, Span),
    Strong(Vec<Inline<'a>>, Span),
    /// Inline literal.
    Code(Cow<'a, str>, Span),
    /// Interpreted text. `role` is empty for the default role.
    Role {
        role: Cow<'a, str>,
        children: Vec<Inline<'a>>,
        span: Span,
    },
    /// Interpreted text whose role takes its content verbatim, with backslashes
    /// (`code`, `math`, and roles declared with one of these or `raw` as base).
    RawRole {
        role: Cow<'a, str>,
        content: Cow<'a, str>,
        span: Span,
    },
    Link {
        url: Cow<'a, str>,
        kind: LinkKind,
        children: Vec<Inline<'a>>,
        span: Span,
    },
    /// A reference to a target defined elsewhere.
    Reference {
        name: Cow<'a, str>,
        kind: RefKind,
        children: Vec<Inline<'a>>,
        span: Span,
    },
    FootnoteRef {
        label: Cow<'a, str>,
        span: Span,
    },
    CitationRef {
        label: Cow<'a, str>,
        span: Span,
    },
    SubstitutionRef {
        name: Cow<'a, str>,
        /// Set when the substitution is also a hyperlink reference
        /// (`|name|_`, `|name|__`).
        reference: Option<RefKind>,
        span: Span,
    },
    /// `` _`name` ``
    InlineTarget(Cow<'a, str>, Span),
}

impl Inline<'_> {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, span)
            | Inline::SoftBreak(span)
            | Inline::Code(_, span)
            | Inline::InlineTarget(_, span)
            | Inline::Emphasis(_, span)
            | Inline::Strong(_, span)
            | Inline::RawRole { span, .. }
            | Inline::Role { span, .. }
            | Inline::Link { span, .. }
            | Inline::Reference { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::CitationRef { span, .. }
            | Inline::SubstitutionRef { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Inline::Text(_, span)
            | Inline::SoftBreak(span)
            | Inline::Code(_, span)
            | Inline::InlineTarget(_, span)
            | Inline::Emphasis(_, span)
            | Inline::Strong(_, span)
            | Inline::RawRole { span, .. }
            | Inline::Role { span, .. }
            | Inline::Link { span, .. }
            | Inline::Reference { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::CitationRef { span, .. }
            | Inline::SubstitutionRef { span, .. } => span,
        }
    }
}

pub(crate) type BlockLists<'b, 'a> = Vec<&'b mut Vec<Block<'a>>>;

impl<'a> Block<'a> {
    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::LiteralBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::Attribution { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::FieldList { span, .. }
            | Block::OptionList { span, .. }
            | Block::LineBlock { span, .. }
            | Block::Table { span, .. }
            | Block::FootnoteDef { span, .. }
            | Block::CitationDef { span, .. }
            | Block::Target(Target { span, .. })
            | Block::SubstitutionDef { span, .. }
            | Block::Directive { span, .. }
            | Block::LiteralDirective { span, .. }
            | Block::ParsedLiteral { span, .. }
            | Block::Comment { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::LiteralBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::Attribution { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::FieldList { span, .. }
            | Block::OptionList { span, .. }
            | Block::LineBlock { span, .. }
            | Block::Table { span, .. }
            | Block::FootnoteDef { span, .. }
            | Block::CitationDef { span, .. }
            | Block::Target(Target { span, .. })
            | Block::SubstitutionDef { span, .. }
            | Block::Directive { span, .. }
            | Block::LiteralDirective { span, .. }
            | Block::ParsedLiteral { span, .. }
            | Block::Comment { span, .. } => span,
        }
    }

    /// Apply `f` to every span of this block except those inside child blocks,
    /// and push the child block lists onto `lists`.
    fn visit_mut<'b>(&'b mut self, f: &mut impl FnMut(&mut Span), lists: &mut BlockLists<'b, 'a>) {
        match self {
            Block::Paragraph { inlines, span }
            | Block::Heading { inlines, span, .. }
            | Block::Attribution { inlines, span }
            | Block::ParsedLiteral { inlines, span, .. } => {
                f(span);
                inline_spans(inlines, f);
            }
            Block::HorizontalRule { span, .. }
            | Block::LiteralBlock { span, .. }
            | Block::LiteralDirective { span, .. }
            | Block::Target(Target { span, .. })
            | Block::Comment { span, .. } => f(span),
            Block::Blockquote { children, span }
            | Block::FootnoteDef { children, span, .. }
            | Block::CitationDef { children, span, .. }
            | Block::SubstitutionDef { children, span, .. } => {
                f(span);
                lists.push(children);
            }
            Block::Directive {
                title,
                children,
                span,
                ..
            } => {
                f(span);
                inline_spans(title, f);
                lists.push(children);
            }
            Block::List { items, span, .. } => {
                f(span);
                for i in items {
                    f(&mut i.span);
                    lists.push(&mut i.children);
                }
            }
            Block::DefinitionList { items, span } => {
                f(span);
                for i in items {
                    f(&mut i.span);
                    inline_spans(&mut i.term, f);
                    for c in &mut i.classifiers {
                        inline_spans(c, f);
                    }
                    lists.push(&mut i.children);
                }
            }
            Block::FieldList { fields, span } => {
                f(span);
                for i in fields {
                    f(&mut i.span);
                    inline_spans(&mut i.name, f);
                    lists.push(&mut i.children);
                }
            }
            Block::OptionList { items, span } => {
                f(span);
                for i in items {
                    f(&mut i.span);
                    lists.push(&mut i.children);
                }
            }
            Block::LineBlock { lines, span } => {
                f(span);
                for l in lines {
                    f(&mut l.span);
                    inline_spans(&mut l.inlines, f);
                }
            }
            Block::Table { rows, span } => {
                f(span);
                for r in rows {
                    f(&mut r.span);
                    for c in &mut r.cells {
                        f(&mut c.span);
                        lists.push(&mut c.children);
                    }
                }
            }
        }
    }
}

fn inline_spans(inlines: &mut [Inline<'_>], f: &mut impl FnMut(&mut Span)) {
    for i in inlines {
        match i {
            Inline::Text(_, span)
            | Inline::SoftBreak(span)
            | Inline::Code(_, span)
            | Inline::InlineTarget(_, span)
            | Inline::RawRole { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::CitationRef { span, .. }
            | Inline::SubstitutionRef { span, .. } => f(span),
            Inline::Emphasis(children, span)
            | Inline::Strong(children, span)
            | Inline::Role { children, span, .. }
            | Inline::Link { children, span, .. }
            | Inline::Reference { children, span, .. } => {
                f(span);
                inline_spans(children, f);
            }
        }
    }
}

impl RstDoc<'_> {
    pub(crate) fn for_each_span(&mut self, mut f: impl FnMut(&mut Span)) {
        let mut lists = vec![&mut self.blocks];
        while let Some(list) = lists.pop() {
            for b in list {
                b.visit_mut(&mut f, &mut lists);
            }
        }
    }

    /// Reset every span to [`Span::NONE`], for structural comparison.
    pub fn strip_spans(&mut self) {
        self.for_each_span(|s| *s = Span::NONE);
    }
}

/// Dismantles the tree with an explicit stack: the derived drop recurses once
/// per nesting level, which deeply nested input would overflow.
impl Drop for RstDoc<'_> {
    fn drop(&mut self) {
        let mut pending = vec![std::mem::take(&mut self.blocks)];
        while let Some(mut blocks) = pending.pop() {
            for b in &mut blocks {
                let mut lists = Vec::new();
                b.visit_mut(&mut |_| {}, &mut lists);
                pending.extend(
                    lists
                        .into_iter()
                        .filter(|l| !l.is_empty())
                        .map(std::mem::take),
                );
            }
        }
    }
}
