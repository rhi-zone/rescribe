//! Markua AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Markua document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MarkuaDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl MarkuaDoc {
    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        doc.blocks.iter_mut().for_each(Block::clear_spans);
        doc
    }
}

/// How a container block is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockForm {
    /// Every line starts with a marker: `> `, `A> `, `W> `.
    #[default]
    Prefix,
    /// Wrapped in `{name}` … `{/name}`.
    Braces,
}

/// How a code block is delimited. Markua gives the forms different default
/// formats: `guess` for backticks and `text` for tildes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeFence {
    #[default]
    Backtick,
    Tilde,
    Indented,
}

/// The source notation of an [`Attribute`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AttributeStyle {
    /// `key: value`
    Unquoted,
    /// `key: 'value'`
    SingleQuoted,
    /// `key: "value"`
    #[default]
    DoubleQuoted,
    /// `#value`, sugar for `id: value`.
    IdSugar,
    /// A line holding only `^`, sugar for `{class: continued-para}`.
    Caret,
}

/// One pair of an attribute list.
///
/// In `value`, an escaped quote is unescaped; other backslashes are kept,
/// because index entries (`i: "Yahoo\!"`) give them meaning.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attribute {
    pub key: String,
    pub value: String,
    pub style: AttributeStyle,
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
        /// Underlined with `===` or `---` rather than prefixed with `#`.
        setext: bool,
        inlines: Vec<Inline>,
        span: Span,
    },
    CodeBlock {
        /// The code, without a final line ending.
        content: String,
        /// First word of the info string: the resource format, including the
        /// `$`, `@`, `!` and `&` shorthands.
        language: Option<String>,
        /// The rest of the info string.
        meta: Option<String>,
        fence: CodeFence,
        span: Span,
    },
    /// Raw HTML, comments included. Markua removes it from its output.
    HtmlBlock {
        content: String,
        span: Span,
    },
    Blockquote {
        form: BlockForm,
        /// Attributes in the `{blockquote, …}` line.
        attributes: Vec<Attribute>,
        children: Vec<Block>,
        span: Span,
    },
    /// An aside, a blurb, or any other `{name}` … `{/name}` block.
    SpecialBlock {
        /// `aside`, `blurb`, or for the lettered blurbs `center`,
        /// `discussion`, `error`, `information`, `question`, `tip`,
        /// `warning`, `exercise`. With [`BlockForm::Braces`], the name in the
        /// braces: also `quiz`, `exercise`, `answer`, `book`, `course`.
        block_type: String,
        form: BlockForm,
        /// Attributes in the `{name, …}` line.
        attributes: Vec<Attribute>,
        children: Vec<Block>,
        span: Span,
    },
    List {
        ordered: bool,
        /// `-`, `+` or `*`; for ordered lists `.` or `)`.
        marker: char,
        items: Vec<ListItem>,
        span: Span,
    },
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `[^label]: …`, or `[^^label]: …` for an endnote.
    FootnoteDefinition {
        label: String,
        endnote: bool,
        children: Vec<Block>,
        span: Span,
    },
    /// `[label]: url "title"`, the target of [`Inline::Reference`].
    LinkDefinition {
        label: String,
        url: String,
        title: Option<String>,
        span: Span,
    },
    /// The first row is the header. Rows keep the cells the source has, which
    /// can be more or fewer than there are columns.
    Table {
        alignments: Vec<Alignment>,
        rows: Vec<TableRow>,
        span: Span,
    },
    HorizontalRule {
        /// `*`, `-` or `_`.
        marker: char,
        span: Span,
    },
    PageBreak {
        span: Span,
    },
    /// A `{keyword argument}` line other than `{pagebreak}`. A closing
    /// `{/name}` with nothing to close has the keyword `/name`.
    Directive {
        keyword: String,
        argument: String,
        span: Span,
    },
    /// A `{key: value, …}` line.
    AttributeList {
        attributes: Vec<Attribute>,
        /// Whether it applies to the next sibling. Detached lists apply to
        /// nothing, except at the start of the document, where they are
        /// document settings.
        attached: bool,
        span: Span,
    },
    /// A document settings block, between a `{` line and a `}` line.
    Settings {
        /// The lines between the braces: `key: value` pairs or JSON members.
        /// See [`settings_entries`](crate::settings::settings_entries).
        content: String,
        span: Span,
    },
    /// A line that starts with `{` and ends with `}` but is neither an attribute
    /// list nor a directive. Markua reports it and leaves it out of its output.
    MalformedBraces {
        /// The line, with the braces.
        content: String,
        span: Span,
    },
    /// A question or choice in a quiz or exercise.
    QuizItem {
        kind: QuizItemKind,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Lines starting with `%`: a hint on the question before.
    QuizHint {
        children: Vec<Block>,
        span: Span,
    },
    /// Lines starting with `!`, after a question whose attributes ask for a
    /// long answer: `words`, `lines` or `pages`.
    WrittenAnswer {
        children: Vec<Block>,
        span: Span,
    },
    /// `! …` after any other question. The content is not parsed as markup,
    /// since fill-in-the-blank answers hold regular expressions and quoted
    /// strings. Every line that starts with `!` is an answer of its own.
    QuizAnswer {
        /// The number after the `!`, or empty.
        points: String,
        content: String,
        span: Span,
    },
}

/// The kind of a [`Block::QuizItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuizItemKind {
    /// `? …`, or `?1 …` with an alternate number. Digits, or empty.
    Question(String),
    /// `a) …`. The letter's case and value encode correctness.
    Choice(char),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alignment {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// A list item.
///
/// A list is loose if any of its items has `preceded_by_blank` or a non-empty
/// `gaps`; see [`is_tight`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListItem {
    /// The number as written. The list starts at the first item's number, and
    /// the others have no effect in Markua.
    pub number: Option<u32>,
    /// A blank line separates this item from the previous one.
    pub preceded_by_blank: bool,
    pub children: Vec<Block>,
    /// Indices of the children separated from the previous child by a blank
    /// line, in ascending order.
    pub gaps: Vec<usize>,
    pub span: Span,
}

/// Whether paragraphs directly inside these list items render unwrapped.
pub fn is_tight(items: &[ListItem]) -> bool {
    items
        .iter()
        .all(|item| !item.preceded_by_blank && item.gaps.is_empty())
}

/// A term and its definitions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DefinitionItem {
    pub term: Vec<Inline>,
    pub definitions: Vec<Definition>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Definition {
    pub children: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

/// The delimiter character of emphasis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Delimiter {
    #[default]
    Asterisk,
    Underscore,
}

/// The form of an [`Inline::Reference`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceForm {
    /// `[text][label]`
    Full,
    /// `[label][]`
    Collapsed,
    /// `[label]`
    Shortcut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathFormat {
    /// `` `…`$ ``
    Latex,
    /// `` `…`@ ``
    AsciiMath,
}

/// ASCII sequences that Markua renders as one typographic character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Substitution {
    /// `--` not preceded by a space.
    EmDash,
    /// `--` preceded by a space.
    EnDash,
    /// `...`
    Ellipsis,
}

impl Substitution {
    /// The character to render.
    pub fn rendered(self) -> &'static str {
        match self {
            Substitution::EmDash => "\u{2014}",
            Substitution::EnDash => "\u{2013}",
            Substitution::Ellipsis => "\u{2026}",
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Substitution::EmDash | Substitution::EnDash => "--",
            Substitution::Ellipsis => "...",
        }
    }
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Text with backslash escapes and character references resolved.
    Text(String, Span),
    Strong {
        delimiter: Delimiter,
        children: Vec<Inline>,
        span: Span,
    },
    Emphasis {
        delimiter: Delimiter,
        children: Vec<Inline>,
        span: Span,
    },
    /// `_…_` when the `italicize-underlines` setting is `false`.
    Underline(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    Subscript(Vec<Inline>, Span),
    Superscript(Vec<Inline>, Span),
    /// `[…]` followed by an [`Inline::AttributeList`].
    Span(Vec<Inline>, Span),
    Code(String, Span),
    Math {
        content: String,
        format: MathFormat,
        span: Span,
    },
    /// `[text](url "title")`. Crosslinks have a `#id` URL.
    Link {
        url: String,
        title: Option<String>,
        children: Vec<Inline>,
        span: Span,
    },
    /// `![alt](url "title")`, a local or web resource of any type.
    Image {
        url: String,
        title: Option<String>,
        alt: Vec<Inline>,
        span: Span,
    },
    /// Bracketed text that is a link or image if the document has a
    /// [`Block::LinkDefinition`] whose [`normalize_label`]ed label matches,
    /// and literal text (brackets included) if it has none.
    Reference {
        /// Source text of the label. For [`ReferenceForm::Collapsed`] and
        /// [`ReferenceForm::Shortcut`] it is also the source of `children`,
        /// and the emitter writes it instead of them.
        label: String,
        form: ReferenceForm,
        image: bool,
        children: Vec<Inline>,
        span: Span,
    },
    /// `<https://example.com>` or `<me@example.com>`.
    Autolink {
        url: String,
        email: bool,
        span: Span,
    },
    /// `[^label]`, or `[^^label]` for an endnote.
    FootnoteRef {
        label: String,
        endnote: bool,
        span: Span,
    },
    /// `{key: value, …}`, applying to the previous sibling. After
    /// [`Inline::Text`] it applies to the last word.
    AttributeList {
        attributes: Vec<Attribute>,
        span: Span,
    },
    /// `:name:`
    Emoji(String, Span),
    /// A fill-in-the-blank line, `length` underscores long.
    Blank {
        length: usize,
        span: Span,
    },
    Substitution(Substitution, Span),
    /// A raw HTML tag or comment. Markua removes it from its output.
    Html(String, Span),
    LineBreak {
        /// Written as a backslash rather than as trailing spaces.
        backslash: bool,
        span: Span,
    },
    SoftBreak(Span),
}

impl Block {
    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::HtmlBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::SpecialBlock { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::FootnoteDefinition { span, .. }
            | Block::LinkDefinition { span, .. }
            | Block::Table { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::PageBreak { span }
            | Block::Directive { span, .. }
            | Block::AttributeList { span, .. }
            | Block::Settings { span, .. }
            | Block::MalformedBraces { span, .. }
            | Block::QuizItem { span, .. }
            | Block::QuizHint { span, .. }
            | Block::WrittenAnswer { span, .. }
            | Block::QuizAnswer { span, .. } => *span,
        }
    }

    pub fn strip_spans(&self) -> Self {
        let mut block = self.clone();
        block.clear_spans();
        block
    }

    fn clear_spans(&mut self) {
        match self {
            Block::Paragraph { inlines, span }
            | Block::Heading { inlines, span, .. }
            | Block::QuizItem { inlines, span, .. } => {
                *span = Span::NONE;
                inlines.iter_mut().for_each(Inline::clear_spans);
            }
            Block::Blockquote { children, span, .. }
            | Block::SpecialBlock { children, span, .. }
            | Block::QuizHint { children, span }
            | Block::WrittenAnswer { children, span }
            | Block::FootnoteDefinition { children, span, .. } => {
                *span = Span::NONE;
                children.iter_mut().for_each(Block::clear_spans);
            }
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    item.children.iter_mut().for_each(Block::clear_spans);
                }
            }
            Block::DefinitionList { items, span } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    item.term.iter_mut().for_each(Inline::clear_spans);
                    for definition in &mut item.definitions {
                        definition.span = Span::NONE;
                        definition.children.iter_mut().for_each(Block::clear_spans);
                    }
                }
            }
            Block::Table { rows, span, .. } => {
                *span = Span::NONE;
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        cell.inlines.iter_mut().for_each(Inline::clear_spans);
                    }
                }
            }
            Block::CodeBlock { span, .. }
            | Block::HtmlBlock { span, .. }
            | Block::LinkDefinition { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::PageBreak { span }
            | Block::Directive { span, .. }
            | Block::AttributeList { span, .. }
            | Block::Settings { span, .. }
            | Block::MalformedBraces { span, .. }
            | Block::QuizAnswer { span, .. } => *span = Span::NONE,
        }
    }
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, span)
            | Inline::Underline(_, span)
            | Inline::Strikethrough(_, span)
            | Inline::Subscript(_, span)
            | Inline::Superscript(_, span)
            | Inline::Span(_, span)
            | Inline::Code(_, span)
            | Inline::Emoji(_, span)
            | Inline::Substitution(_, span)
            | Inline::Html(_, span)
            | Inline::SoftBreak(span)
            | Inline::Strong { span, .. }
            | Inline::Emphasis { span, .. }
            | Inline::Math { span, .. }
            | Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::Reference { span, .. }
            | Inline::Autolink { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::AttributeList { span, .. }
            | Inline::Blank { span, .. }
            | Inline::LineBreak { span, .. } => *span,
        }
    }

    pub fn strip_spans(&self) -> Self {
        let mut inline = self.clone();
        inline.clear_spans();
        inline
    }

    fn clear_spans(&mut self) {
        match self {
            Inline::Strong { children, span, .. }
            | Inline::Emphasis { children, span, .. }
            | Inline::Link { children, span, .. }
            | Inline::Image {
                alt: children,
                span,
                ..
            }
            | Inline::Reference { children, span, .. }
            | Inline::Underline(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Subscript(children, span)
            | Inline::Superscript(children, span)
            | Inline::Span(children, span) => {
                *span = Span::NONE;
                children.iter_mut().for_each(Inline::clear_spans);
            }
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Emoji(_, span)
            | Inline::Substitution(_, span)
            | Inline::Html(_, span)
            | Inline::SoftBreak(span)
            | Inline::Math { span, .. }
            | Inline::Autolink { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::AttributeList { span, .. }
            | Inline::Blank { span, .. }
            | Inline::LineBreak { span, .. } => *span = Span::NONE,
        }
    }
}

/// The form in which link labels are compared: case-folded, with whitespace
/// runs collapsed.
pub fn normalize_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for word in label.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        // Uppercasing first folds characters such as `ß` and `ẞ` together.
        out.push_str(&word.to_uppercase().to_lowercase());
    }
    out
}
