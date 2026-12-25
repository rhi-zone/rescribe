//! DokuWiki syntax tree.
//!
//! Every node's span is the byte range of the whole construct, delimiters included, in the
//! original input.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed DokuWiki document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DokuwikiDoc {
    pub blocks: Vec<Block>,
}

impl DokuwikiDoc {
    /// Replace every span with [`Span::NONE`].
    pub fn strip_spans(mut self) -> Self {
        strip_blocks(&mut self.blocks);
        self
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// DokuWiki headlines hold plain text: markup characters in them are literal.
    Heading {
        /// 1 (`======`) to 5 (`==`).
        level: u8,
        text: String,
        span: Span,
    },
    /// `<code language filename [options]>...</code>`.
    ///
    /// `content` excludes one newline after the opening tag and one before the closing tag.
    CodeBlock {
        language: Option<String>,
        filename: Option<String>,
        /// Highlighting options, brackets included.
        options: Option<String>,
        content: String,
        span: Span,
    },
    /// `<file language filename [options]>...</file>`; same shape as [`Block::CodeBlock`].
    FileBlock {
        language: Option<String>,
        filename: Option<String>,
        options: Option<String>,
        content: String,
        span: Span,
    },
    /// Lines indented by two spaces or a tab. `content` excludes the indentation.
    Preformatted {
        content: String,
        span: Span,
    },
    Blockquote {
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
    HorizontalRule(Span),
    /// `<HTML>...</HTML>` or `<PHP>...</PHP>`; `format` is `html` or `php`.
    RawBlock {
        format: String,
        content: String,
        span: Span,
    },
}

/// A list item: its content, then any nested lists.
#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub inlines: Vec<Inline>,
    pub children: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    /// Whether the row is in the leading run of rows with at least one `^`, at most two `|` and
    /// at least twice as many `^` as `|`, counting every separator. DokuWiki makes these rows
    /// the table head, unless the table has no others. Independent of [`TableCell::is_header`].
    pub is_header: bool,
    /// The separator that ends the row, as the syntax requires. DokuWiki doesn't render the
    /// last cell of a row without one.
    pub closed_by: Option<Separator>,
    pub span: Span,
}

/// What separates table cells. The one before a cell gives its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Separator {
    /// `^`
    Header,
    /// `|`
    Data,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    /// Introduced by `^` rather than `|`.
    pub is_header: bool,
    pub align: Option<Align>,
    /// 1 plus the number of empty cells (`||`) that follow. Those are taken to have this cell's
    /// separator; another one isn't kept.
    pub colspan: usize,
    /// A `:::` cell, which extends the cell above it. DokuWiki shows an empty cell instead if
    /// there is none, or if that cell is in the table head and this one isn't.
    pub continues_above: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
}

/// How a link was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSyntax {
    /// `[[target]]` or `[[target|label]]`.
    Bracket,
    /// A URL or Windows share in running text.
    Bare,
    /// `<user@example.org>`.
    Email,
}

/// The part of a link after `|`. Text markup is literal there; one image is allowed.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkLabel {
    Text(String, Span),
    Image(Image),
}

/// `{{ target?params |title}}`.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub url: String,
    /// What follows the last `?` of the target: size, linking, caching, alignment.
    pub params: Option<String>,
    pub alt: Option<String>,
    /// Alignment from spaces inside the braces. [`Image::effective_align`] also reads `params`.
    pub align: Option<Align>,
    pub span: Span,
}

impl Image {
    /// Width and height in pixels, from the first `W` or `WxH` in the parameters.
    pub fn size(&self) -> (Option<u32>, Option<u32>) {
        let Some(params) = &self.params else {
            return (None, None);
        };
        let Some(start) = params.find(|c: char| c.is_ascii_digit()) else {
            return (None, None);
        };
        let digits = |s: &str| {
            let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            (s[..end].parse().ok(), end)
        };
        let rest = &params[start..];
        let (width, end) = digits(rest);
        let height = rest[end..]
            .strip_prefix(['x', 'X'])
            .and_then(|h| digits(h).0);
        (width, height)
    }

    /// Alignment DokuWiki applies: `?left`, `?right` or `?center` win over spaces.
    pub fn effective_align(&self) -> Option<Align> {
        let params = self.params.as_deref().unwrap_or("").to_ascii_lowercase();
        [
            ("left", Align::Left),
            ("right", Align::Right),
            ("center", Align::Center),
        ]
        .into_iter()
        .filter_map(|(word, align)| params.find(word).map(|at| (at, align)))
        .min_by_key(|(at, _)| *at)
        .map(|(_, align)| align)
        .or(self.align)
    }
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Source text with no active markup. Emitting keeps it from forming markup with what is
    /// next to it, but writes markup inside it as is: `Text("**a**")` reads back as bold. Use
    /// [`Inline::literal`] for arbitrary text.
    Text(String, Span),
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    Underline(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    Superscript(Vec<Inline>, Span),
    Subscript(Vec<Inline>, Span),
    /// `''monospace''`, which may hold other markup.
    Code(Vec<Inline>, Span),
    /// `%%text%%`, or `<nowiki>text</nowiki>` if `tag`. Emitting uses the other form if the
    /// content rules out this one.
    Nowiki {
        content: String,
        tag: bool,
        span: Span,
    },
    Link {
        /// The target as written.
        url: String,
        label: Option<LinkLabel>,
        syntax: LinkSyntax,
        span: Span,
    },
    Image(Image),
    /// `((...))`. DokuWiki makes no paragraphs in footnotes. Lists, tables, quotes, rules and
    /// indented code in them are [`Inline::Embedded`].
    Footnote(Vec<Inline>, Span),
    /// `\\` followed by a blank or a line end.
    LineBreak(Span),
    /// A line end in the source, with the blanks around it.
    SoftBreak(Span),
    /// Characters DokuWiki replaces typographically, such as `->`, `...` or `640x480`, as
    /// written. See [`entity_replacement`].
    Entity(String, Span),
    /// A smiley as written, such as `:-)` or `FIXME`.
    Smiley(String, Span),
    /// `~~name~~`: `NOTOC`, `NOCACHE` or `INFO:...`.
    Macro {
        name: String,
        span: Span,
    },
    /// `{{rss>source}}`: the feed URL and its parameters.
    Rss {
        source: String,
        span: Span,
    },
    /// `<html>...</html>` or `<php>...</php>`.
    Raw {
        format: String,
        content: String,
        span: Span,
    },
    /// A block among inline content: [`Block::CodeBlock`], [`Block::FileBlock`] or
    /// [`Block::RawBlock`] in a list item, table cell or footnote, and any block but paragraphs
    /// and headlines directly in a footnote. DokuWiki has no syntax for others.
    Embedded(Box<Block>),
}

impl Inline {
    /// Inlines that render as exactly `text`, with [`Inline::Nowiki`] around anything DokuWiki
    /// would interpret. `in_table` also protects cell separators.
    pub fn literal(text: &str, in_table: bool) -> Vec<Inline> {
        crate::scan::literal(text, in_table)
    }
}

/// The text DokuWiki's default configuration shows for an [`Inline::Entity`].
pub fn entity_replacement(source: &str) -> Option<String> {
    if let Some((_, to)) = crate::scan::ENTITIES
        .iter()
        .find(|(from, _)| *from == source)
    {
        return Some((*to).to_string());
    }
    let (width, height) = source.split_once(['x', 'X'])?;
    Some(format!("{width}\u{d7}{height}"))
}

fn strip_blocks(blocks: &mut [Block]) {
    for block in blocks {
        strip_block(block);
    }
}

fn strip_block(block: &mut Block) {
    match block {
        Block::Paragraph { inlines, span } => {
            *span = Span::NONE;
            strip_inlines(inlines);
        }
        Block::Blockquote { children, span } => {
            *span = Span::NONE;
            strip_blocks(children);
        }
        Block::List { items, span, .. } => {
            *span = Span::NONE;
            for item in items {
                item.span = Span::NONE;
                strip_inlines(&mut item.inlines);
                strip_blocks(&mut item.children);
            }
        }
        Block::Table { rows, span } => {
            *span = Span::NONE;
            for row in rows {
                row.span = Span::NONE;
                for cell in &mut row.cells {
                    cell.span = Span::NONE;
                    strip_inlines(&mut cell.inlines);
                }
            }
        }
        Block::Heading { span, .. }
        | Block::CodeBlock { span, .. }
        | Block::FileBlock { span, .. }
        | Block::Preformatted { span, .. }
        | Block::HorizontalRule(span)
        | Block::RawBlock { span, .. } => *span = Span::NONE,
    }
}

fn strip_inlines(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::Underline(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span)
            | Inline::Code(children, span)
            | Inline::Footnote(children, span) => {
                *span = Span::NONE;
                strip_inlines(children);
            }
            Inline::Link { label, span, .. } => {
                *span = Span::NONE;
                match label {
                    Some(LinkLabel::Text(_, span)) => *span = Span::NONE,
                    Some(LinkLabel::Image(image)) => image.span = Span::NONE,
                    None => {}
                }
            }
            Inline::Embedded(block) => strip_block(block),
            Inline::Image(Image { span, .. })
            | Inline::Text(_, span)
            | Inline::Nowiki { span, .. }
            | Inline::LineBreak(span)
            | Inline::SoftBreak(span)
            | Inline::Entity(_, span)
            | Inline::Smiley(_, span)
            | Inline::Macro { span, .. }
            | Inline::Rss { span, .. }
            | Inline::Raw { span, .. } => *span = Span::NONE,
        }
    }
}
