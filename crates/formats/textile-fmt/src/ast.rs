//! Textile AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Textile document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextileDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl TextileDoc {
    /// Replace every span with [`Span::NONE`], for structural comparison.
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        strip_blocks(&mut self.blocks);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// `<`
    Left,
    /// `>`
    Right,
    /// `=`
    Center,
    /// `<>`
    Justify,
}

impl Align {
    pub fn as_str(self) -> &'static str {
        match self {
            Align::Left => "left",
            Align::Right => "right",
            Align::Center => "center",
            Align::Justify => "justify",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "left" => Align::Left,
            "right" => Align::Right,
            "center" => Align::Center,
            "justify" => Align::Justify,
            _ => return None,
        })
    }

    pub(crate) fn marker(self) -> &'static str {
        match self {
            Align::Left => "<",
            Align::Right => ">",
            Align::Center => "=",
            Align::Justify => "<>",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VAlign {
    /// `^`
    Top,
    /// `-`
    Middle,
    /// `~`
    Bottom,
}

impl VAlign {
    pub fn as_str(self) -> &'static str {
        match self {
            VAlign::Top => "top",
            VAlign::Middle => "middle",
            VAlign::Bottom => "bottom",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "top" => VAlign::Top,
            "middle" => VAlign::Middle,
            "bottom" => VAlign::Bottom,
            _ => return None,
        })
    }

    pub(crate) fn marker(self) -> char {
        match self {
            VAlign::Top => '^',
            VAlign::Middle => '-',
            VAlign::Bottom => '~',
        }
    }
}

/// Textile attributes: `(class#id){style}[lang]`, plus alignment and padding
/// where the construct allows them.
///
/// Values are kept as written, also those that Textile implementations ignore
/// because of the characters in them (`bc[c++].`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockAttrs {
    pub class: Option<String>,
    pub id: Option<String>,
    pub style: Option<String>,
    pub lang: Option<String>,
    pub align: Option<Align>,
    /// On a footnote definition, `Top` (`fn1^.`) asks for a link back to the
    /// reference instead.
    pub valign: Option<VAlign>,
    /// Left padding in ems, one per `(`.
    pub indent_left: u8,
    /// Right padding in ems, one per `)`.
    pub indent_right: u8,
}

impl BlockAttrs {
    pub fn is_empty(&self) -> bool {
        *self == BlockAttrs::default()
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        attrs: BlockAttrs,
        /// Rendered without a `<p>` around it: the text starts with a space or
        /// contains a tag of a block element. Never set along with `attrs`.
        bare: bool,
        span: Span,
    },
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        attrs: BlockAttrs,
        span: Span,
    },
    /// `bc.` or, when `preformatted`, `pre.`.
    CodeBlock {
        content: String,
        preformatted: bool,
        /// For `bc`, `lang` is the programming language; `class` is used for
        /// that too, by convention.
        attrs: BlockAttrs,
        span: Span,
    },
    Blockquote {
        blocks: Vec<Block>,
        attrs: BlockAttrs,
        /// Source URL, from `bq.:url`.
        cite: Option<String>,
        /// `bq..`: the quote runs until the next block signature, across blank
        /// lines.
        extended: bool,
        span: Span,
    },
    List {
        ordered: bool,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        attrs: BlockAttrs,
        summary: Option<String>,
        caption: Option<TableCaption>,
        /// Column group specification, verbatim, without the leading `|:` and
        /// the trailing `|`.
        columns: Option<String>,
        rows: Vec<TableRow>,
        span: Span,
    },
    /// `---` as a block of its own. Pandoc's extension; php-textile has no
    /// syntax for a rule.
    HorizontalRule { span: Span },
    /// `fn1. content`
    FootnoteDef {
        label: String,
        attrs: BlockAttrs,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Endnote definition: `note#label. content`
    NoteDef {
        label: String,
        /// Which links back to the references to show: `*` all, `^` first,
        /// `!` none.
        backlinks: Option<char>,
        attrs: BlockAttrs,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `notelist.`: where the endnotes are rendered.
    NoteList {
        attrs: BlockAttrs,
        /// First character used to label the links back.
        start: Option<char>,
        /// `^` first reference only, `!` none.
        backlinks: Option<char>,
        /// `+`: list notes that are never referenced too.
        unreferenced: bool,
        span: Span,
    },
    DefinitionList {
        style: DefinitionStyle,
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `[name]url`: a link whose URL is `name` points to `url`. Definitions
    /// may follow their uses.
    LinkAlias {
        name: String,
        url: String,
        span: Span,
    },
    /// `###. text`
    Comment { content: String, span: Span },
    /// `notextile. content`: HTML, passed through verbatim.
    Raw { content: String, span: Span },
    /// HTML that Textile passes through because it is a block of its own: one
    /// element that is neither inline nor a container for text, such as
    /// `<style>`, a comment, or nothing but `<br>`, `<hr>` and `<img>`.
    Html { content: String, span: Span },
}

/// A list item. Attributes on a list's first item apply to the list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListItem {
    pub attrs: BlockAttrs,
    /// `#5`: digits, start numbering there. `#_`: continue the previous list.
    /// Has an effect only on a list's first item.
    pub number: Option<String>,
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefinitionStyle {
    /// `; term` and `: description` lines, nested as `;;` and `::`.
    Textile,
    /// `- term := description`
    RedCloth,
}

/// One term or one description. In [`Textile`](DefinitionStyle::Textile)
/// style, attributes on a list's first item apply to the list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionItem {
    pub is_term: bool,
    pub attrs: BlockAttrs,
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// `|=. caption`
#[derive(Debug, Clone, PartialEq)]
pub struct TableCaption {
    pub attrs: BlockAttrs,
    pub inlines: Vec<Inline>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowGroupKind {
    /// `|^.`
    Head,
    /// `|-.`
    Body,
    /// `|~.`
    Foot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowGroup {
    pub kind: RowGroupKind,
    pub attrs: BlockAttrs,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableRow {
    pub attrs: BlockAttrs,
    /// The row group that begins with this row.
    pub group: Option<RowGroup>,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableCell {
    pub is_header: bool,
    pub attrs: BlockAttrs,
    pub colspan: Option<u32>,
    pub rowspan: Option<u32>,
    /// Paragraphs and lists.
    pub blocks: Vec<Block>,
    /// Includes the `|` that opens the cell.
    pub span: Span,
}

/// Phrase modifiers: the delimiter pairs that wrap inline content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhraseKind {
    /// `*strong*`
    Strong,
    /// `**bold**`
    Bold,
    /// `_emphasis_`
    Emphasis,
    /// `__italic__`
    Italic,
    /// `-deleted-`
    Deleted,
    /// `+inserted+`
    Inserted,
    /// `^superscript^`
    Superscript,
    /// `~subscript~`
    Subscript,
    /// `??citation??`
    Citation,
    /// `%span%`
    Span,
}

impl PhraseKind {
    pub(crate) const COUNT: usize = 10;

    pub fn delimiter(self) -> &'static str {
        match self {
            PhraseKind::Strong => "*",
            PhraseKind::Bold => "**",
            PhraseKind::Emphasis => "_",
            PhraseKind::Italic => "__",
            PhraseKind::Deleted => "-",
            PhraseKind::Inserted => "+",
            PhraseKind::Superscript => "^",
            PhraseKind::Subscript => "~",
            PhraseKind::Citation => "??",
            PhraseKind::Span => "%",
        }
    }

    pub(crate) fn from_run(byte: u8, len: usize) -> Option<Self> {
        Some(match (byte, len) {
            (b'*', 1) => PhraseKind::Strong,
            (b'*', 2) => PhraseKind::Bold,
            (b'_', 1) => PhraseKind::Emphasis,
            (b'_', 2) => PhraseKind::Italic,
            (b'-', 1) => PhraseKind::Deleted,
            (b'+', 1) => PhraseKind::Inserted,
            (b'^', 1) => PhraseKind::Superscript,
            (b'~', 1) => PhraseKind::Subscript,
            (b'?', 2) => PhraseKind::Citation,
            (b'%', 1) => PhraseKind::Span,
            _ => return None,
        })
    }
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    Phrase {
        kind: PhraseKind,
        attrs: BlockAttrs,
        /// Source URL, from `??:url text??`.
        cite: Option<String>,
        /// Written as `[*text*]`, which works in the middle of a word.
        bracketed: bool,
        children: Vec<Inline>,
        span: Span,
    },
    /// `@code@` or `<code>code</code>`
    Code(String, Span),
    Link {
        /// As written; may name a [`Block::LinkAlias`].
        url: String,
        title: Option<String>,
        attrs: BlockAttrs,
        /// Written as `["text":url]`.
        bracketed: bool,
        /// Empty when written as `$`, which shows the URL itself.
        children: Vec<Inline>,
        span: Span,
    },
    Image {
        url: String,
        alt: Option<String>,
        attrs: BlockAttrs,
        /// Link target, from `!src!:href`.
        href: Option<String>,
        /// Written as `[!src!]`.
        bracketed: bool,
        span: Span,
    },
    /// `[1]`, or `[1!]` when not `linked`.
    FootnoteRef {
        label: String,
        linked: bool,
        span: Span,
    },
    /// Endnote reference: `[#label]`, or `[#label!]` when not `linked`.
    NoteRef {
        label: String,
        attrs: BlockAttrs,
        linked: bool,
        span: Span,
    },
    /// A newline followed by text, which Textile renders as `<br>`.
    LineBreak(Span),
    /// A newline followed by white space or `|`, which stays white space.
    SoftBreak(Span),
    /// `==content==` or `<notextile>content</notextile>`
    Raw(String, Span),
    /// An HTML tag, comment, `<pre>` element, or a character reference this
    /// crate doesn't decode; verbatim.
    Html(String, Span),
    /// `ABC(meaning)`
    Acronym {
        text: String,
        title: String,
        span: Span,
    },
}

impl Block {
    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::HorizontalRule { span }
            | Block::FootnoteDef { span, .. }
            | Block::NoteDef { span, .. }
            | Block::NoteList { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::LinkAlias { span, .. }
            | Block::Comment { span, .. }
            | Block::Raw { span, .. }
            | Block::Html { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Blockquote { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::HorizontalRule { span }
            | Block::FootnoteDef { span, .. }
            | Block::NoteDef { span, .. }
            | Block::NoteList { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::LinkAlias { span, .. }
            | Block::Comment { span, .. }
            | Block::Raw { span, .. }
            | Block::Html { span, .. } => span,
        }
    }
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::LineBreak(span)
            | Inline::SoftBreak(span)
            | Inline::Raw(_, span)
            | Inline::Html(_, span)
            | Inline::Phrase { span, .. }
            | Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::NoteRef { span, .. }
            | Inline::Acronym { span, .. } => *span,
        }
    }

    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::LineBreak(span)
            | Inline::SoftBreak(span)
            | Inline::Raw(_, span)
            | Inline::Html(_, span)
            | Inline::Phrase { span, .. }
            | Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::FootnoteRef { span, .. }
            | Inline::NoteRef { span, .. }
            | Inline::Acronym { span, .. } => span,
        }
    }
}

fn strip_blocks(blocks: &mut [Block]) {
    for block in blocks {
        *block.span_mut() = Span::NONE;
        match block {
            Block::Paragraph { inlines, .. }
            | Block::Heading { inlines, .. }
            | Block::FootnoteDef { inlines, .. }
            | Block::NoteDef { inlines, .. } => strip_inlines(inlines),
            Block::Blockquote { blocks, .. } => strip_blocks(blocks),
            Block::List { items, .. } => {
                for item in items {
                    item.span = Span::NONE;
                    strip_blocks(&mut item.blocks);
                }
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    item.span = Span::NONE;
                    strip_blocks(&mut item.blocks);
                }
            }
            Block::Table { caption, rows, .. } => {
                if let Some(caption) = caption {
                    caption.span = Span::NONE;
                    strip_inlines(&mut caption.inlines);
                }
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        strip_blocks(&mut cell.blocks);
                    }
                }
            }
            Block::CodeBlock { .. }
            | Block::HorizontalRule { .. }
            | Block::NoteList { .. }
            | Block::LinkAlias { .. }
            | Block::Comment { .. }
            | Block::Raw { .. }
            | Block::Html { .. } => {}
        }
    }
}

fn strip_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        *inline.span_mut() = Span::NONE;
        if let Inline::Phrase { children, .. } | Inline::Link { children, .. } = inline {
            strip_inlines(children);
        }
    }
}
