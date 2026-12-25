//! Jira wiki markup AST.
//!
//! Every node has the byte range of its whole construct, delimiters included, in the original
//! input. Nodes built by hand can use [`Span::NONE`].

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed Jira document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JiraDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl JiraDoc {
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        self.blocks.iter_mut().for_each(Block::clear_spans);
        self
    }
}

/// A macro parameter or image attribute: `name=value`, or a bare `value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: Option<String>,
    pub value: String,
}

/// The character that marks one level of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMarker {
    /// `*`: disc bullets.
    Asterisk,
    /// `-`: square bullets.
    Dash,
    /// `#`: numbered.
    Hash,
}

impl ListMarker {
    pub fn is_ordered(self) -> bool {
        self == ListMarker::Hash
    }

    pub fn as_char(self) -> char {
        match self {
            ListMarker::Asterisk => '*',
            ListMarker::Dash => '-',
            ListMarker::Hash => '#',
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `{code:language|name=value}`. The language is the first unnamed parameter; it is always
    /// written first.
    CodeBlock {
        content: String,
        language: Option<String>,
        params: Vec<Param>,
        span: Span,
    },
    Noformat {
        content: String,
        params: Vec<Param>,
        span: Span,
    },
    /// `bq. text`: a one-paragraph quote.
    QuoteLine {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `{quote}...{quote}`.
    Blockquote {
        params: Vec<Param>,
        children: Vec<Block>,
        span: Span,
    },
    /// `{panel:title=T|name=value}`. The title is always written first.
    Panel {
        title: Option<String>,
        params: Vec<Param>,
        children: Vec<Block>,
        span: Span,
    },
    List {
        marker: ListMarker,
        items: Vec<ListItem>,
        span: Span,
    },
    Table {
        rows: Vec<TableRow>,
        span: Span,
    },
    HorizontalRule {
        span: Span,
    },
}

impl Block {
    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::Noformat { span, .. }
            | Block::QuoteLine { span, .. }
            | Block::Blockquote { span, .. }
            | Block::Panel { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::HorizontalRule { span } => *span,
        }
    }

    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    fn clear_spans(&mut self) {
        match self {
            Block::Paragraph { inlines, span }
            | Block::Heading { inlines, span, .. }
            | Block::QuoteLine { inlines, span } => {
                *span = Span::NONE;
                inlines.iter_mut().for_each(Inline::clear_spans);
            }
            Block::CodeBlock { span, .. }
            | Block::Noformat { span, .. }
            | Block::HorizontalRule { span } => *span = Span::NONE,
            Block::Blockquote { children, span, .. } | Block::Panel { children, span, .. } => {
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
            Block::Table { rows, span } => {
                *span = Span::NONE;
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        cell.children.iter_mut().for_each(Block::clear_spans);
                    }
                }
            }
        }
    }
}

/// A list item. A marker that skips a level (`** x` with no `*` item before it) gives an item
/// whose only child is the deeper list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub children: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

/// A table cell. The span starts at the cell's opening `|` or `||` and ends before the next.
#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub is_header: bool,
    pub children: Vec<Block>,
    pub span: Span,
}

/// How a link was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkForm {
    /// `[text|target]`.
    Alias,
    /// `[target]`. The children are a label derived from the target and aren't written.
    Bare,
    /// A URL in running text. The children are the URL itself and aren't written.
    Auto,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    /// `*text*`
    Bold(Vec<Inline>, Span),
    /// `_text_`
    Italic(Vec<Inline>, Span),
    /// `+text+`
    Underline(Vec<Inline>, Span),
    /// `-text-`
    Strikethrough(Vec<Inline>, Span),
    /// `^text^`
    Superscript(Vec<Inline>, Span),
    /// `~text~`
    Subscript(Vec<Inline>, Span),
    /// `??text??`
    Citation(Vec<Inline>, Span),
    /// `{{text}}`: monospaced text, in which no other markup applies.
    Code(String, Span),
    /// The target is kept as written, including the `^` of an attachment or `~` of a user.
    Link {
        url: String,
        /// The third part of `[text|target|title]`.
        title: Option<String>,
        form: LinkForm,
        children: Vec<Inline>,
        span: Span,
    },
    /// `!url|attributes!`
    Image {
        url: String,
        attributes: Vec<Param>,
        span: Span,
    },
    /// `{color:red}text{color}`
    ColorSpan {
        color: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// `[~name]`
    Mention(String, Span),
    /// `{anchor:name}`
    Anchor(String, Span),
    /// `\\`
    LineBreak(Span),
    /// The end of a source line inside a paragraph, which Jira also displays as a line break.
    Newline(Span),
    /// `--` between spaces.
    EnDash(Span),
    /// `---` between spaces.
    EmDash(Span),
    /// An emoticon as written, e.g. `(/)`; see [`emoticon_symbol`](crate::emoticon_symbol).
    Emoticon(String, Span),
    /// A character reference as written, e.g. `&copy;`; see
    /// [`decode_entity`](crate::decode_entity). Numeric references to ASCII punctuation are
    /// [`Inline::Text`] instead, since they are how punctuation is escaped.
    Entity(String, Span),
    /// A tag of a macro this crate doesn't model, verbatim: `{toc}`. Only `{html}`, whose body
    /// isn't wiki markup, comes with its body and closing tag: `{html}<b>x</b>{html}`. Also a
    /// `{color}` tag without a match in its paragraph.
    Macro(String, Span),
}

impl Inline {
    pub fn span(&self) -> Span {
        match self {
            Inline::Text(_, s)
            | Inline::Bold(_, s)
            | Inline::Italic(_, s)
            | Inline::Underline(_, s)
            | Inline::Strikethrough(_, s)
            | Inline::Superscript(_, s)
            | Inline::Subscript(_, s)
            | Inline::Citation(_, s)
            | Inline::Code(_, s)
            | Inline::Mention(_, s)
            | Inline::Anchor(_, s)
            | Inline::LineBreak(s)
            | Inline::Newline(s)
            | Inline::EnDash(s)
            | Inline::EmDash(s)
            | Inline::Emoticon(_, s)
            | Inline::Entity(_, s)
            | Inline::Macro(_, s) => *s,
            Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::ColorSpan { span, .. } => *span,
        }
    }

    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    fn clear_spans(&mut self) {
        match self {
            Inline::Bold(c, s)
            | Inline::Italic(c, s)
            | Inline::Underline(c, s)
            | Inline::Strikethrough(c, s)
            | Inline::Superscript(c, s)
            | Inline::Subscript(c, s)
            | Inline::Citation(c, s)
            | Inline::Link {
                children: c,
                span: s,
                ..
            }
            | Inline::ColorSpan {
                children: c,
                span: s,
                ..
            } => {
                *s = Span::NONE;
                c.iter_mut().for_each(Inline::clear_spans);
            }
            Inline::Text(_, s)
            | Inline::Code(_, s)
            | Inline::Mention(_, s)
            | Inline::Anchor(_, s)
            | Inline::LineBreak(s)
            | Inline::Newline(s)
            | Inline::EnDash(s)
            | Inline::EmDash(s)
            | Inline::Emoticon(_, s)
            | Inline::Entity(_, s)
            | Inline::Macro(_, s)
            | Inline::Image { span: s, .. } => *s = Span::NONE,
        }
    }
}

/// The text a reader sees: no markup, with entities and emoticons as characters.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    collect(inlines, &mut out);
    out
}

fn collect(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(s, _) | Inline::Code(s, _) | Inline::Macro(s, _) => out.push_str(s),
            Inline::Bold(c, _)
            | Inline::Italic(c, _)
            | Inline::Underline(c, _)
            | Inline::Strikethrough(c, _)
            | Inline::Superscript(c, _)
            | Inline::Subscript(c, _)
            | Inline::Citation(c, _)
            | Inline::Link { children: c, .. }
            | Inline::ColorSpan { children: c, .. } => collect(c, out),
            Inline::Image { url, .. } => out.push_str(url),
            Inline::Mention(s, _) => {
                out.push('~');
                out.push_str(s);
            }
            Inline::Anchor(..) => {}
            Inline::LineBreak(_) | Inline::Newline(_) => out.push('\n'),
            Inline::EnDash(_) => out.push('\u{2013}'),
            Inline::EmDash(_) => out.push('\u{2014}'),
            Inline::Emoticon(s, _) => out.push_str(crate::emoticon_symbol(s).unwrap_or(s)),
            Inline::Entity(s, _) => match crate::decode_entity(s) {
                Some(c) => out.push(c),
                None => out.push_str(s),
            },
        }
    }
}
