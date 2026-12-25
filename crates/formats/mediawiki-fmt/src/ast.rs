//! MediaWiki AST types.
//!
//! Text fields hold decoded text: character references (`&amp;`, `&#39;`) in
//! the source become the characters they stand for, and the writer escapes
//! whatever would otherwise read as markup. Fields documented as *raw* hold
//! source text verbatim.
//!
//! Every node has a [`Span`] covering its full construct, delimiters included,
//! in bytes of the original input.

use std::borrow::Cow;

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// Containers nest at most this deep, for blocks and for inlines separately.
/// Openers beyond it are kept as text, so no consumer recursing over a parsed
/// tree can exhaust the stack. Links, images and apostrophe markup add a bounded
/// number of levels to the inline depth.
pub const MAX_DEPTH: usize = 64;

/// A parsed MediaWiki document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediawikiDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl MediawikiDoc {
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        strip_blocks(&mut self.blocks);
        self
    }
}

/// The name (lowercase) and raw attribute text of an HTML tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtmlTag<'a> {
    pub name: Cow<'a, str>,
    pub attrs: Cow<'a, str>,
}

impl<'a> HtmlTag<'a> {
    pub fn new(name: impl Into<Cow<'a, str>>) -> Self {
        HtmlTag {
            name: name.into(),
            attrs: Cow::Borrowed(""),
        }
    }

    pub fn into_owned(self) -> HtmlTag<'static> {
        HtmlTag {
            name: Cow::Owned(self.name.into_owned()),
            attrs: Cow::Owned(self.attrs.into_owned()),
        }
    }

    pub(crate) fn borrowed(&self) -> HtmlTag<'_> {
        HtmlTag {
            name: Cow::Borrowed(&self.name),
            attrs: Cow::Borrowed(&self.attrs),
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
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Lines starting with a space. Inline markup applies inside, and a
    /// [`Inline::SoftBreak`] separates the lines.
    Preformatted {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `<syntaxhighlight>`, or `<source>` as `tag` says.
    CodeBlock {
        tag: String,
        language: Option<String>,
        /// Raw attributes other than `lang`.
        attrs: String,
        content: String,
        span: Span,
    },
    /// `<pre>`.
    PreBlock {
        attrs: String,
        content: String,
        span: Span,
    },
    List {
        ordered: bool,
        items: Vec<ListItem>,
        span: Span,
    },
    /// `;` and `:` lines. A `:` without a preceding `;` is how wikitext
    /// indents, so any order of terms and descriptions occurs.
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `----`, or `<hr>` if `tag` is set.
    HorizontalRule {
        tag: Option<HtmlTag<'static>>,
        span: Span,
    },
    Table {
        /// Raw attributes.
        attrs: String,
        /// Usually at most one, before the rows.
        captions: Vec<TableCaption>,
        rows: Vec<TableRow>,
        span: Span,
    },
    Blockquote {
        attrs: String,
        children: Vec<Block>,
        span: Span,
    },
    /// Any other block-level HTML tag wikitext allows, e.g. `<div>`.
    HtmlBlock {
        tag: HtmlTag<'static>,
        children: Vec<Block>,
        span: Span,
    },
    /// A comment on a line of its own.
    Comment {
        content: String,
        span: Span,
    },
    /// `#REDIRECT [[target]]` at the start of a page.
    Redirect {
        /// Raw link target.
        target: String,
        span: Span,
    },
    /// Markup to emit verbatim. The parser never produces it.
    RawBlock {
        content: String,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefinitionKind {
    /// `;`
    Term,
    /// `:`
    Description {
        /// Written after its term on one line: `; term : description`.
        same_line: bool,
    },
}

/// A term or a description in a definition list.
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionItem {
    pub kind: DefinitionKind,
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableCaption {
    pub attrs: String,
    pub inlines: Vec<Inline>,
    /// How many rows come before it: 0 unless the source has it out of place.
    pub row: usize,
    pub span: Span,
}

/// A table row.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    /// Whether a `|-` line starts the row. Optional for the first row; the
    /// writer always writes it for the others.
    pub marker: bool,
    pub attrs: String,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

/// A table cell.
#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub is_header: bool,
    /// Separated from the previous cell by `||` or `!!` on the same line.
    pub same_line: bool,
    pub attrs: String,
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    /// `[[target|text]]`
    Internal,
    /// `[url text]`
    External,
    /// A URL standing on its own in the text.
    Bare,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text {
        text: String,
        span: Span,
    },
    /// `'''`, or `<b>`/`<strong>` if `tag` is set.
    Bold {
        tag: Option<HtmlTag<'static>>,
        children: Vec<Inline>,
        span: Span,
    },
    /// `''`, or `<i>`/`<em>` if `tag` is set.
    Italic {
        tag: Option<HtmlTag<'static>>,
        children: Vec<Inline>,
        span: Span,
    },
    /// `<s>`, `<strike>` or `<del>`.
    Strikeout {
        tag: HtmlTag<'static>,
        children: Vec<Inline>,
        span: Span,
    },
    Underline {
        attrs: String,
        children: Vec<Inline>,
        span: Span,
    },
    Subscript {
        attrs: String,
        children: Vec<Inline>,
        span: Span,
    },
    Superscript {
        attrs: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// `<code>` or `<tt>`. Inline markup applies inside.
    Code {
        tag: HtmlTag<'static>,
        children: Vec<Inline>,
        span: Span,
    },
    /// Any other inline HTML tag wikitext allows, e.g. `<span>`.
    Html {
        tag: HtmlTag<'static>,
        children: Vec<Inline>,
        span: Span,
    },
    Link {
        kind: LinkKind,
        /// Page title or URL.
        target: String,
        /// Link text; empty if the source gives none.
        children: Vec<Inline>,
        /// Letters directly after `]]`, which MediaWiki shows as part of the
        /// link text: `[[bus]]es`.
        trail: String,
        span: Span,
    },
    /// `[[File:...]]`
    Image {
        /// `File`, `Image` or a case variant.
        namespace: String,
        target: String,
        /// Raw parameters other than the caption, e.g. `thumb`, `100px`.
        options: Vec<String>,
        caption: Vec<Inline>,
        span: Span,
    },
    /// `<br>`
    LineBreak {
        attrs: String,
        span: Span,
    },
    /// A line ending within a block.
    SoftBreak {
        span: Span,
    },
    /// `<ref>`
    FootnoteRef {
        /// The `name` attribute, empty if there is none.
        label: String,
        /// Raw attributes other than `name`.
        attrs: String,
        /// `None` for a self-closing reference to a named note.
        content: Option<Vec<Inline>>,
        span: Span,
    },
    /// `<math>`
    MathInline {
        attrs: String,
        /// Raw TeX.
        source: String,
        span: Span,
    },
    /// `{{...}}`, with raw content. A template parameter `{{{1}}}` has the
    /// content `{1}`.
    Template {
        content: String,
        span: Span,
    },
    Nowiki {
        content: String,
        span: Span,
    },
    /// A behavior switch such as `__TOC__`, underscores included.
    MagicWord {
        word: String,
        span: Span,
    },
    Comment {
        content: String,
        span: Span,
    },
    /// Any other extension tag, e.g. `<gallery>` or `<references/>`.
    Extension {
        tag: HtmlTag<'static>,
        /// Raw content; `None` for a self-closing tag.
        content: Option<String>,
        span: Span,
    },
    /// Markup to emit verbatim. The parser produces it for a closing tag that
    /// closes nothing, which MediaWiki does not display.
    RawInline {
        content: String,
        span: Span,
    },
}

fn strip_blocks(blocks: &mut [Block]) {
    blocks.iter_mut().for_each(Block::clear_spans);
}

fn strip_inlines(inlines: &mut [Inline]) {
    inlines.iter_mut().for_each(Inline::clear_spans);
}

impl Block {
    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    pub fn span(&self) -> Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::Preformatted { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::PreBlock { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::Table { span, .. }
            | Block::Blockquote { span, .. }
            | Block::HtmlBlock { span, .. }
            | Block::Comment { span, .. }
            | Block::Redirect { span, .. }
            | Block::RawBlock { span, .. } => *span,
        }
    }

    #[cfg(feature = "reader-ast")]
    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Block::Paragraph { span, .. }
            | Block::Heading { span, .. }
            | Block::Preformatted { span, .. }
            | Block::CodeBlock { span, .. }
            | Block::PreBlock { span, .. }
            | Block::List { span, .. }
            | Block::DefinitionList { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::Table { span, .. }
            | Block::Blockquote { span, .. }
            | Block::HtmlBlock { span, .. }
            | Block::Comment { span, .. }
            | Block::Redirect { span, .. }
            | Block::RawBlock { span, .. } => span,
        }
    }

    fn clear_spans(&mut self) {
        match self {
            Block::Paragraph { inlines, span }
            | Block::Heading { inlines, span, .. }
            | Block::Preformatted { inlines, span } => {
                *span = Span::NONE;
                strip_inlines(inlines);
            }
            Block::CodeBlock { span, .. }
            | Block::PreBlock { span, .. }
            | Block::HorizontalRule { span, .. }
            | Block::Comment { span, .. }
            | Block::Redirect { span, .. }
            | Block::RawBlock { span, .. } => *span = Span::NONE,
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    strip_blocks(&mut item.blocks);
                }
            }
            Block::DefinitionList { items, span } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    strip_blocks(&mut item.blocks);
                }
            }
            Block::Table {
                captions,
                rows,
                span,
                ..
            } => {
                *span = Span::NONE;
                for c in captions {
                    c.span = Span::NONE;
                    strip_inlines(&mut c.inlines);
                }
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        strip_blocks(&mut cell.blocks);
                    }
                }
            }
            Block::Blockquote { children, span, .. } | Block::HtmlBlock { children, span, .. } => {
                *span = Span::NONE;
                strip_blocks(children);
            }
        }
    }
}

impl Inline {
    pub fn text(text: impl Into<String>) -> Self {
        Inline::Text {
            text: text.into(),
            span: Span::NONE,
        }
    }

    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    pub fn span(&self) -> Span {
        match self {
            Inline::Text { span, .. }
            | Inline::LineBreak { span, .. }
            | Inline::SoftBreak { span }
            | Inline::MathInline { span, .. }
            | Inline::Template { span, .. }
            | Inline::Nowiki { span, .. }
            | Inline::MagicWord { span, .. }
            | Inline::Comment { span, .. }
            | Inline::Extension { span, .. }
            | Inline::RawInline { span, .. }
            | Inline::Bold { span, .. }
            | Inline::Italic { span, .. }
            | Inline::Strikeout { span, .. }
            | Inline::Underline { span, .. }
            | Inline::Subscript { span, .. }
            | Inline::Superscript { span, .. }
            | Inline::Code { span, .. }
            | Inline::Html { span, .. }
            | Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::FootnoteRef { span, .. } => *span,
        }
    }

    #[cfg(feature = "reader-ast")]
    pub(crate) fn span_mut(&mut self) -> &mut Span {
        match self {
            Inline::Text { span, .. }
            | Inline::LineBreak { span, .. }
            | Inline::SoftBreak { span }
            | Inline::MathInline { span, .. }
            | Inline::Template { span, .. }
            | Inline::Nowiki { span, .. }
            | Inline::MagicWord { span, .. }
            | Inline::Comment { span, .. }
            | Inline::Extension { span, .. }
            | Inline::RawInline { span, .. }
            | Inline::Bold { span, .. }
            | Inline::Italic { span, .. }
            | Inline::Strikeout { span, .. }
            | Inline::Underline { span, .. }
            | Inline::Subscript { span, .. }
            | Inline::Superscript { span, .. }
            | Inline::Code { span, .. }
            | Inline::Html { span, .. }
            | Inline::Link { span, .. }
            | Inline::Image { span, .. }
            | Inline::FootnoteRef { span, .. } => span,
        }
    }

    fn clear_spans(&mut self) {
        match self {
            Inline::Text { span, .. }
            | Inline::LineBreak { span, .. }
            | Inline::SoftBreak { span }
            | Inline::MathInline { span, .. }
            | Inline::Template { span, .. }
            | Inline::Nowiki { span, .. }
            | Inline::MagicWord { span, .. }
            | Inline::Comment { span, .. }
            | Inline::Extension { span, .. }
            | Inline::RawInline { span, .. } => *span = Span::NONE,
            Inline::Bold { children, span, .. }
            | Inline::Italic { children, span, .. }
            | Inline::Strikeout { children, span, .. }
            | Inline::Underline { children, span, .. }
            | Inline::Subscript { children, span, .. }
            | Inline::Superscript { children, span, .. }
            | Inline::Code { children, span, .. }
            | Inline::Html { children, span, .. }
            | Inline::Link { children, span, .. }
            | Inline::Image {
                caption: children,
                span,
                ..
            } => {
                *span = Span::NONE;
                strip_inlines(children);
            }
            Inline::FootnoteRef { content, span, .. } => {
                *span = Span::NONE;
                if let Some(content) = content {
                    strip_inlines(content);
                }
            }
        }
    }

    #[cfg(feature = "reader-ast")]
    pub(crate) fn children_mut(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Inline::Bold { children, .. }
            | Inline::Italic { children, .. }
            | Inline::Strikeout { children, .. }
            | Inline::Underline { children, .. }
            | Inline::Subscript { children, .. }
            | Inline::Superscript { children, .. }
            | Inline::Code { children, .. }
            | Inline::Html { children, .. }
            | Inline::Link { children, .. }
            | Inline::Image {
                caption: children, ..
            } => Some(children),
            Inline::FootnoteRef { content, .. } => content.as_mut(),
            _ => None,
        }
    }
}
