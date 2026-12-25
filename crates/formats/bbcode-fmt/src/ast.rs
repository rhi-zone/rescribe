//! BBCode AST types: nodes, tags, spans, diagnostics.

use std::borrow::Cow;

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed BBCode document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BbcodeDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl BbcodeDoc {
    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        clear_blocks(&mut doc.blocks);
        doc
    }
}

// ── Tags ──────────────────────────────────────────────────────────────────────

/// What a start tag says besides which node it starts: `[quote=Bob time=2]`
/// has the value `Bob` and the attribute `time`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tag {
    /// The tag name (lowercase), if it is one of the less common names of the
    /// node: `strike` for [`Inline::Strikethrough`], `php` or `html` for
    /// [`Block::CodeBlock`], `h` (as in `[h=2]`) for [`Block::Heading`],
    /// `inlinecode` for [`Inline::Code`], `nobbc` or `plain` for
    /// [`Inline::Noparse`]. In a heading, where [`Inline::Code`] can come from
    /// a block tag, also `code`, `php`, `html` or `pre`. The writer ignores
    /// other names.
    pub alias: Option<Cow<'static, str>>,
    /// `Bob` in `[quote=Bob]`.
    pub value: Option<Value>,
    pub attributes: Vec<Attribute>,
}

/// `name=value`, or just `name`, inside a start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    /// ASCII letters, digits, `-` and `_`; the parser makes it lowercase.
    pub name: String,
    pub value: Option<Value>,
}

/// The value of a tag or attribute.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Value {
    /// Without quotes and escapes.
    pub text: String,
    pub quotes: Quotes,
}

/// The quotes around a value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Quotes {
    /// Double quotes if the value can't do without, and otherwise none.
    #[default]
    Auto,
    /// Double quotes that aren't needed.
    Double,
    Single,
}

impl<S: Into<String>> From<S> for Value {
    /// A value with [`Quotes::Auto`].
    fn from(text: S) -> Self {
        Value {
            text: text.into(),
            quotes: Quotes::Auto,
        }
    }
}

impl Tag {
    /// `[tag=value]`
    pub fn with_value(value: impl Into<Value>) -> Self {
        Tag {
            value: Some(value.into()),
            ..Tag::default()
        }
    }

    /// Add `name=value`.
    pub fn with_attribute(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.attributes.push(Attribute {
            name: name.into(),
            value: Some(value.into()),
        });
        self
    }

    /// The text of [`Tag::value`].
    pub fn value(&self) -> Option<&str> {
        self.value.as_ref().map(|value| value.text.as_str())
    }

    /// The value of the attribute `name`. The last one counts.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        let mut matching = self.attributes.iter().rev().filter(|a| a.name == name);
        matching.find_map(|a| Some(a.value.as_ref()?.text.as_str()))
    }

    /// The attribute `name`, or else the value of the tag. `[url=x]` and
    /// `[url url=x]` mean the same; so do `[list=a]` and `[list type=a]`.
    pub fn argument(&self, name: &str) -> Option<&str> {
        self.attribute(name).or(self.value())
    }

    /// The language of a [`Block::CodeBlock`].
    pub fn language(&self) -> Option<&str> {
        self.argument("lang").or(self
            .alias
            .as_deref()
            .filter(|a| matches!(*a, "php" | "html")))
    }

    /// Whether the items of a [`Block::List`] are numbered or lettered.
    pub fn is_ordered_list(&self) -> bool {
        self.argument("type").is_some_and(|t| {
            matches!(t, "1" | "a" | "A" | "i" | "I")
                || ["decimal", "lower", "upper"]
                    .iter()
                    .any(|p| t.starts_with(p))
        })
    }

    /// The author of a [`Block::Blockquote`], without the post number that
    /// vBulletin appends (`Bob;123` or `Bob;n123`).
    pub fn quote_author(&self) -> Option<&str> {
        let author = self.argument("author")?;
        if let Some((name, id)) = author.rsplit_once(';') {
            let id = id.strip_prefix('n').unwrap_or(id);
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                return Some(name);
            }
        }
        Some(author)
    }

    /// Width and height of an [`Inline::Image`], from `[img=1x2]` or
    /// `[img width=1 height=2]`.
    pub fn image_size(&self) -> (Option<u32>, Option<u32>) {
        let pair = self.value().and_then(|value| {
            let (width, height) = value.split_once(['x', 'X'])?;
            Some((width.parse().ok()?, height.parse().ok()?))
        });
        let number = |name| self.attribute(name)?.parse().ok();
        (
            number("width").or(pair.map(|p| p.0)),
            number("height").or(pair.map(|p| p.1)),
        )
    }

    /// The URL of an [`Inline::Image`], if it is in the start tag: `src=…`, or
    /// a value that looks like one, since `[img=…]` can also be a size.
    pub fn image_source(&self) -> Option<&str> {
        self.attribute("src").or(self
            .value()
            .filter(|value| value.starts_with('/') || value.contains("://")))
    }
}

// ── Blocks ────────────────────────────────────────────────────────────────────

/// Block-level element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Line ends beyond the two that may separate blocks. There are none
    /// directly in a list, table or row.
    BlankLines {
        count: usize,
        span: Span,
    },
    /// `[code]`, `[php]` or `[html]`; see [`Tag::language`]. `content`
    /// excludes the line end after the start tag and the one before the end
    /// tag.
    CodeBlock {
        tag: Tag,
        content: String,
        span: Span,
    },
    /// See [`Tag::quote_author`].
    Blockquote {
        tag: Tag,
        children: Vec<Block>,
        span: Span,
    },
    /// See [`Tag::is_ordered_list`].
    List {
        tag: Tag,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        tag: Tag,
        rows: Vec<TableRow>,
        span: Span,
    },
    HorizontalRule {
        tag: Tag,
        /// `[hr][/hr]`, as vBulletin writes it.
        has_end_tag: bool,
        span: Span,
    },
    Heading {
        /// 1 to 6.
        level: u8,
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    Alignment {
        kind: AlignKind,
        tag: Tag,
        children: Vec<Block>,
        span: Span,
    },
    /// The title is the argument `title`.
    Spoiler {
        tag: Tag,
        children: Vec<Block>,
        span: Span,
    },
    /// `[pre]`; `content` as for [`Block::CodeBlock`].
    Preformatted {
        tag: Tag,
        content: String,
        span: Span,
    },
    Indent {
        tag: Tag,
        children: Vec<Block>,
        span: Span,
    },
}

/// Alignment kind for `[center]`, `[left]`, `[right]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignKind {
    Center,
    Left,
    Right,
}

/// A `[*]` list item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListItem {
    pub tag: Tag,
    pub children: Vec<Block>,
    pub span: Span,
}

/// A table row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableRow {
    pub tag: Tag,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

/// A `[td]` or `[th]` table cell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableCell {
    pub is_header: bool,
    pub tag: Tag,
    pub children: Vec<Block>,
    pub span: Span,
}

// ── Inlines ───────────────────────────────────────────────────────────────────

/// Inline element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String, Span),
    /// A line end inside a paragraph or heading. Forums show it as `<br>`.
    LineBreak(Span),
    Bold {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    Italic {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    Underline {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    Strikethrough {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    Subscript {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    Superscript {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    /// `[url=…]label[/url]`; the URL is the argument `url`.
    Link {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    /// `[url]…[/url]` without a URL in the start tag.
    BareLink {
        tag: Tag,
        url: String,
        span: Span,
    },
    /// `[email=…]label[/email]`; the address is the argument `email`.
    Email {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    /// `[email]…[/email]` without an address in the start tag.
    BareEmail {
        tag: Tag,
        addr: String,
        span: Span,
    },
    /// The value is the argument `color`.
    Color {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    /// The value is the argument `size`. A number is a percentage in phpBB,
    /// and a step from 1 to 7 in vBulletin.
    Size {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    /// The name is the argument `font`.
    Font {
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
    /// `[icode]` or `[inlinecode]`.
    Code {
        tag: Tag,
        content: String,
        span: Span,
    },
    Noparse {
        tag: Tag,
        content: String,
        span: Span,
    },
    /// `[img]url[/img]`. `url` is `None` if the start tag has it; see
    /// [`Tag::image_source`].
    Image {
        tag: Tag,
        url: Option<String>,
        span: Span,
    },
    /// `[youtube]`, `[video]` or `[media]`; `name` says which.
    Media {
        name: Cow<'static, str>,
        tag: Tag,
        content: String,
        span: Span,
    },
    /// Any other tag around inline content. The parser produces it for
    /// `highlight`, `thread`, `post`, `attach`, `attachment` and `flash`;
    /// written with any other `name`, it is read back as text.
    Span {
        name: Cow<'static, str>,
        tag: Tag,
        children: Vec<Inline>,
        span: Span,
    },
}

// ── Stripping spans ───────────────────────────────────────────────────────────

fn clear_blocks(blocks: &mut [Block]) {
    for block in blocks {
        let span = match block {
            Block::Paragraph { inlines, span }
            | Block::Heading {
                children: inlines,
                span,
                ..
            } => {
                clear_inlines(inlines);
                span
            }
            Block::Blockquote { children, span, .. }
            | Block::Alignment { children, span, .. }
            | Block::Spoiler { children, span, .. }
            | Block::Indent { children, span, .. } => {
                clear_blocks(children);
                span
            }
            Block::List { items, span, .. } => {
                for item in items {
                    item.span = Span::NONE;
                    clear_blocks(&mut item.children);
                }
                span
            }
            Block::Table { rows, span, .. } => {
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        clear_blocks(&mut cell.children);
                    }
                }
                span
            }
            Block::BlankLines { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::Preformatted { span, .. } => span,
        };
        *span = Span::NONE;
    }
}

fn clear_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        let span = match inline {
            Inline::Bold { children, span, .. }
            | Inline::Italic { children, span, .. }
            | Inline::Underline { children, span, .. }
            | Inline::Strikethrough { children, span, .. }
            | Inline::Subscript { children, span, .. }
            | Inline::Superscript { children, span, .. }
            | Inline::Link { children, span, .. }
            | Inline::Email { children, span, .. }
            | Inline::Color { children, span, .. }
            | Inline::Size { children, span, .. }
            | Inline::Font { children, span, .. }
            | Inline::Span { children, span, .. } => {
                clear_inlines(children);
                span
            }
            Inline::Text(_, span)
            | Inline::LineBreak(span)
            | Inline::BareLink { span, .. }
            | Inline::BareEmail { span, .. }
            | Inline::Code { span, .. }
            | Inline::Noparse { span, .. }
            | Inline::Image { span, .. }
            | Inline::Media { span, .. } => span,
        };
        *span = Span::NONE;
    }
}
