//! AST types for MultiMarkdown documents.
//!
//! These follow the types of `commonmark_fmt::ast`, with MultiMarkdown's own
//! constructs added wherever inlines or blocks can be. Spans are half-open byte
//! ranges into the input and cover the whole construct, delimiters included.

pub use crate::options::*;
pub use commonmark_fmt::FrontMatter;
pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed MultiMarkdown document.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct MmdDoc {
    pub metadata: Vec<MetadataEntry>,
    pub metadata_style: MetadataStyle,
    /// YAML or TOML that isn't MultiMarkdown metadata. Documents have one or the
    /// other.
    pub front_matter: Option<FrontMatter>,
    pub blocks: Vec<MmdBlock>,
    /// Link reference definitions in source order, wherever in the document they
    /// appeared. Spans say where; the emitter puts a definition without one, and
    /// those after it, at the end.
    pub link_defs: Vec<LinkDef>,
}

impl MmdDoc {
    /// Return a copy of this document with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> MmdDoc {
        let mut doc = self.clone();
        for entry in &mut doc.metadata {
            entry.span = Span::NONE;
        }
        if let Some(front_matter) = &mut doc.front_matter {
            front_matter.span = Span::NONE;
        }
        for def in &mut doc.link_defs {
            def.span = Span::NONE;
        }
        clear_spans(doc.blocks.iter_mut().collect(), Vec::new());
        doc
    }
}

/// The derived drop would recurse once per nesting level, which overflows the
/// stack on input such as a line of 100,000 `>`.
impl Drop for MmdDoc {
    fn drop(&mut self) {
        let mut blocks = std::mem::take(&mut self.blocks);
        let mut inlines = Vec::new();
        loop {
            if let Some(block) = blocks.pop() {
                block.into_children(&mut blocks, &mut inlines);
            } else if let Some(mut inline) = inlines.pop() {
                if let Some(children) = inline.children_mut() {
                    inlines.append(children);
                }
            } else {
                break;
            }
        }
    }
}

/// A block-level node.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum MmdBlock {
    Paragraph {
        inlines: Vec<MmdInline>,
        span: Span,
    },
    Heading {
        /// 1 to 6.
        level: u8,
        style: HeadingStyle,
        inlines: Vec<MmdInline>,
        /// The label at the end: `# Text [label]`. A heading without one is
        /// referred to by its text.
        anchor: Option<String>,
        span: Span,
    },
    CodeBlock {
        /// The whole info string, with escapes and entities resolved.
        language: Option<String>,
        /// Ends with a newline unless empty.
        content: String,
        style: CodeBlockStyle,
        span: Span,
    },
    HtmlBlock {
        /// Ends with a newline.
        content: String,
        span: Span,
    },
    Blockquote {
        blocks: Vec<MmdBlock>,
        span: Span,
    },
    List {
        kind: ListKind,
        items: Vec<MmdListItem>,
        /// Items of tight lists hold `Paragraph`s too, though they are rendered
        /// without paragraph tags.
        tight: bool,
        span: Span,
    },
    ThematicBreak {
        marker: ThematicBreakMarker,
        span: Span,
    },
    Table {
        alignments: Vec<ColumnAlignment>,
        head: MmdTableRow,
        rows: Vec<MmdTableRow>,
        span: Span,
    },
    /// `[^label]: content`
    FootnoteDefinition {
        label: String,
        blocks: Vec<MmdBlock>,
        span: Span,
    },
    DefinitionList {
        items: Vec<MmdDefinitionListItem>,
        /// As for [`MmdBlock::List`].
        tight: bool,
        span: Span,
    },
    /// `[#label]: content`, or the same with another [`NoteKind`]'s sigil.
    NoteDefinition {
        kind: NoteKind,
        label: String,
        content: Vec<MmdInline>,
        span: Span,
    },
}

/// A header or body row of a [`MmdBlock::Table`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct MmdTableRow {
    pub cells: Vec<MmdTableCell>,
    pub span: Span,
}

/// A table cell. Cells added to complete a short row have an empty span at the
/// end of that row.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct MmdTableCell {
    pub inlines: Vec<MmdInline>,
    pub span: Span,
}

/// A term and its definitions; a term can have several.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct MmdDefinitionListItem {
    pub term: Vec<MmdInline>,
    pub definitions: Vec<Vec<MmdBlock>>,
    pub span: Span,
}

/// An item of a [`MmdBlock::List`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct MmdListItem {
    pub blocks: Vec<MmdBlock>,
    pub span: Span,
    /// Checkbox state; `None` for ordinary items.
    pub checked: Option<bool>,
}

/// An inline node.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum MmdInline {
    Text {
        content: String,
        span: Span,
    },
    SoftBreak {
        span: Span,
    },
    HardBreak {
        style: HardBreakStyle,
        span: Span,
    },
    Emphasis {
        marker: EmphasisMarker,
        inlines: Vec<MmdInline>,
        span: Span,
    },
    Strong {
        marker: EmphasisMarker,
        inlines: Vec<MmdInline>,
        span: Span,
    },
    /// `~~text~~`
    Strikethrough {
        inlines: Vec<MmdInline>,
        span: Span,
    },
    Superscript {
        style: ScriptStyle,
        inlines: Vec<MmdInline>,
        span: Span,
    },
    Subscript {
        style: ScriptStyle,
        inlines: Vec<MmdInline>,
        span: Span,
    },
    Code {
        content: String,
        span: Span,
    },
    HtmlInline {
        content: String,
        span: Span,
    },
    Link {
        inlines: Vec<MmdInline>,
        url: String,
        title: Option<String>,
        kind: LinkKind,
        span: Span,
    },
    Image {
        /// The image description. Alt text is its [`plain_text`].
        inlines: Vec<MmdInline>,
        url: String,
        title: Option<String>,
        kind: LinkKind,
        span: Span,
    },
    /// `[^label]`
    FootnoteReference {
        label: String,
        span: Span,
    },
    /// `$math$` or `\\(math\\)`; `source` is verbatim.
    InlineMath {
        source: String,
        style: MathStyle,
        span: Span,
    },
    /// `$$math$$` or `\\[math\\]`; `source` is verbatim.
    DisplayMath {
        source: String,
        style: MathStyle,
        span: Span,
    },
    /// `[locator][#label]`. The locator is empty in `[][#label]`.
    Citation {
        locator: Vec<MmdInline>,
        label: String,
        span: Span,
    },
    /// `[#text]`, or the same with another [`NoteKind`]'s sigil. The text is the
    /// label of a definition or, if there is none by that label, the content of
    /// the note itself.
    Note {
        kind: NoteKind,
        inlines: Vec<MmdInline>,
        span: Span,
    },
    /// `[target]`, or `[target][]` if `collapsed`. The target is a heading's
    /// label or text. If there is no such heading, this is only text in
    /// brackets.
    CrossReference {
        inlines: Vec<MmdInline>,
        collapsed: bool,
        span: Span,
    },
}

/// The text of `inlines` without markup. Line breaks become spaces; raw HTML and
/// footnote references are left out.
pub fn plain_text(inlines: &[MmdInline]) -> String {
    let mut out = String::new();
    let mut stack = vec![inlines.iter()];
    while let Some(iter) = stack.last_mut() {
        let Some(inline) = iter.next() else {
            stack.pop();
            continue;
        };
        match inline {
            MmdInline::Text { content, .. } | MmdInline::Code { content, .. } => {
                out.push_str(content);
            }
            MmdInline::InlineMath { source, .. } | MmdInline::DisplayMath { source, .. } => {
                out.push_str(source);
            }
            MmdInline::SoftBreak { .. } | MmdInline::HardBreak { .. } => out.push(' '),
            MmdInline::HtmlInline { .. } | MmdInline::FootnoteReference { .. } => {}
            _ => stack.extend(inline.children().map(|c| c.iter())),
        }
    }
    out
}

impl MmdBlock {
    pub fn span(&self) -> Span {
        match self {
            MmdBlock::Paragraph { span, .. }
            | MmdBlock::Heading { span, .. }
            | MmdBlock::CodeBlock { span, .. }
            | MmdBlock::HtmlBlock { span, .. }
            | MmdBlock::Blockquote { span, .. }
            | MmdBlock::List { span, .. }
            | MmdBlock::ThematicBreak { span, .. }
            | MmdBlock::Table { span, .. }
            | MmdBlock::FootnoteDefinition { span, .. }
            | MmdBlock::DefinitionList { span, .. }
            | MmdBlock::NoteDefinition { span, .. } => *span,
        }
    }

    /// Return a copy with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> MmdBlock {
        let mut block = self.clone();
        clear_spans(vec![&mut block], Vec::new());
        block
    }

    fn into_children(self, blocks: &mut Vec<MmdBlock>, inlines: &mut Vec<MmdInline>) {
        match self {
            MmdBlock::Paragraph { inlines: c, .. }
            | MmdBlock::Heading { inlines: c, .. }
            | MmdBlock::NoteDefinition { content: c, .. } => inlines.extend(c),
            MmdBlock::Blockquote { blocks: c, .. }
            | MmdBlock::FootnoteDefinition { blocks: c, .. } => blocks.extend(c),
            MmdBlock::List { items, .. } => {
                blocks.extend(items.into_iter().flat_map(|i| i.blocks));
            }
            MmdBlock::Table { head, rows, .. } => {
                for row in std::iter::once(head).chain(rows) {
                    inlines.extend(row.cells.into_iter().flat_map(|c| c.inlines));
                }
            }
            MmdBlock::DefinitionList { items, .. } => {
                for item in items {
                    inlines.extend(item.term);
                    blocks.extend(item.definitions.into_iter().flatten());
                }
            }
            MmdBlock::CodeBlock { .. }
            | MmdBlock::HtmlBlock { .. }
            | MmdBlock::ThematicBreak { .. } => {}
        }
    }
}

impl MmdInline {
    /// Return a copy with all spans set to [`Span::NONE`].
    pub fn strip_spans(&self) -> MmdInline {
        let mut inline = self.clone();
        clear_spans(Vec::new(), vec![&mut inline]);
        inline
    }

    fn children(&self) -> Option<&Vec<MmdInline>> {
        match self {
            MmdInline::Emphasis { inlines, .. }
            | MmdInline::Strong { inlines, .. }
            | MmdInline::Strikethrough { inlines, .. }
            | MmdInline::Superscript { inlines, .. }
            | MmdInline::Subscript { inlines, .. }
            | MmdInline::Link { inlines, .. }
            | MmdInline::Image { inlines, .. }
            | MmdInline::Citation {
                locator: inlines, ..
            }
            | MmdInline::Note { inlines, .. }
            | MmdInline::CrossReference { inlines, .. } => Some(inlines),
            _ => None,
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<MmdInline>> {
        match self {
            MmdInline::Emphasis { inlines, .. }
            | MmdInline::Strong { inlines, .. }
            | MmdInline::Strikethrough { inlines, .. }
            | MmdInline::Superscript { inlines, .. }
            | MmdInline::Subscript { inlines, .. }
            | MmdInline::Link { inlines, .. }
            | MmdInline::Image { inlines, .. }
            | MmdInline::Citation {
                locator: inlines, ..
            }
            | MmdInline::Note { inlines, .. }
            | MmdInline::CrossReference { inlines, .. } => Some(inlines),
            _ => None,
        }
    }

    fn span_mut(&mut self) -> &mut Span {
        match self {
            MmdInline::Text { span, .. }
            | MmdInline::SoftBreak { span }
            | MmdInline::HardBreak { span, .. }
            | MmdInline::Emphasis { span, .. }
            | MmdInline::Strong { span, .. }
            | MmdInline::Strikethrough { span, .. }
            | MmdInline::Superscript { span, .. }
            | MmdInline::Subscript { span, .. }
            | MmdInline::Code { span, .. }
            | MmdInline::HtmlInline { span, .. }
            | MmdInline::Link { span, .. }
            | MmdInline::Image { span, .. }
            | MmdInline::FootnoteReference { span, .. }
            | MmdInline::InlineMath { span, .. }
            | MmdInline::DisplayMath { span, .. }
            | MmdInline::Citation { span, .. }
            | MmdInline::Note { span, .. }
            | MmdInline::CrossReference { span, .. } => span,
        }
    }
}

fn clear_spans<'a>(mut blocks: Vec<&'a mut MmdBlock>, mut inlines: Vec<&'a mut MmdInline>) {
    while let Some(block) = blocks.pop() {
        match block {
            MmdBlock::Paragraph { inlines: c, span }
            | MmdBlock::Heading {
                inlines: c, span, ..
            }
            | MmdBlock::NoteDefinition {
                content: c, span, ..
            } => {
                *span = Span::NONE;
                inlines.extend(c);
            }
            MmdBlock::Blockquote { blocks: c, span }
            | MmdBlock::FootnoteDefinition {
                blocks: c, span, ..
            } => {
                *span = Span::NONE;
                blocks.extend(c);
            }
            MmdBlock::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    blocks.extend(&mut item.blocks);
                }
            }
            MmdBlock::CodeBlock { span, .. }
            | MmdBlock::HtmlBlock { span, .. }
            | MmdBlock::ThematicBreak { span, .. } => *span = Span::NONE,
            MmdBlock::Table {
                head, rows, span, ..
            } => {
                *span = Span::NONE;
                for row in std::iter::once(head).chain(rows) {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        inlines.extend(&mut cell.inlines);
                    }
                }
            }
            MmdBlock::DefinitionList { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    inlines.extend(&mut item.term);
                    blocks.extend(item.definitions.iter_mut().flatten());
                }
            }
        }
    }
    while let Some(inline) = inlines.pop() {
        *inline.span_mut() = Span::NONE;
        if let Some(children) = inline.children_mut() {
            inlines.extend(children);
        }
    }
}
