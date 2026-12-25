//! The POD syntax tree.
//!
//! Trees can be nested as deeply as the input was. Parsing, emitting,
//! [`PodDoc::strip_spans`], [`collect_inline_text`] and dropping a [`PodDoc`]
//! use constant stack space; the derived `Clone`, `Debug` and `PartialEq`
//! recurse, as does dropping a [`Block`] or [`Inline`] outside a `PodDoc`.

use std::borrow::Cow;

use crate::entities::resolve_entity;
use crate::link::LinkTarget;

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed POD document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PodDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl PodDoc {
    /// Reset every span in the tree, for comparing trees by content.
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for block in &mut self.blocks {
            block.clear_spans();
        }
        self
    }
}

impl Drop for PodDoc {
    fn drop(&mut self) {
        let mut blocks = std::mem::take(&mut self.blocks);
        let mut inlines = Vec::new();
        while let Some(mut block) = blocks.pop() {
            match &mut block {
                Block::Heading { inlines: ch, .. } | Block::Paragraph { inlines: ch, .. } => {
                    inlines.append(ch);
                }
                Block::List { items, .. } => {
                    for item in items {
                        blocks.append(&mut item.blocks);
                    }
                }
                Block::DefinitionList { items, .. } => {
                    for item in items {
                        inlines.append(&mut item.term);
                        blocks.append(&mut item.desc);
                    }
                }
                Block::BlockQuote { blocks: ch, .. } | Block::Region { blocks: ch, .. } => {
                    blocks.append(ch);
                }
                Block::CodeBlock { .. }
                | Block::RawBlock { .. }
                | Block::ForBlock { .. }
                | Block::Encoding { .. }
                | Block::Command { .. }
                | Block::NonPod { .. } => {}
            }
            while let Some(mut inline) = inlines.pop() {
                if let Some(children) = inline.children_mut() {
                    inlines.append(children);
                }
            }
        }
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// `=head1` to `=head6`.
    Heading {
        level: u32,
        inlines: Vec<Inline>,
        span: Span,
    },
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// A verbatim paragraph, or a run of them separated by blank lines.
    /// `content` is the source text, including its indentation, without the
    /// final newline.
    CodeBlock {
        content: String,
        span: Span,
    },
    /// `=over` whose first item is `=item *` (or a bare `=item`) or `=item 1.`
    List {
        ordered: bool,
        /// What followed `=over`, as written.
        indent: Option<String>,
        items: Vec<ListItem>,
        span: Span,
    },
    /// `=over` whose first item is `=item text`.
    DefinitionList {
        indent: Option<String>,
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `=over` whose first paragraph isn't an `=item`.
    BlockQuote {
        indent: Option<String>,
        blocks: Vec<Block>,
        span: Span,
    },
    /// `=begin format` ... `=end format`: data that isn't POD. Regions nested
    /// inside are kept as source text in `content`. A region interrupted by
    /// `=cut` becomes one `RawBlock` per part, with [`Block::NonPod`] between.
    RawBlock {
        format: String,
        /// The rest of the `=begin` paragraph after the format name.
        parameter: String,
        /// The data paragraphs, without surrounding blank lines.
        content: String,
        span: Span,
    },
    /// `=for format text`, where `format` doesn't start with a colon.
    ForBlock {
        format: String,
        content: String,
        span: Span,
    },
    /// `=begin :format` ... `=end :format`, or `=for :format text`: ordinary
    /// POD meant for one output format.
    Region {
        /// The format name, including its colon.
        format: String,
        parameter: String,
        /// Written as `=for`; `blocks` is then at most one paragraph.
        is_for: bool,
        blocks: Vec<Block>,
        span: Span,
    },
    /// `=encoding name`. A tree is written in the encoding it declares.
    Encoding {
        encoding: String,
        span: Span,
    },
    /// A command POD doesn't define, or an `=end` that closes nothing.
    Command {
        /// The command name without its `=`.
        name: String,
        /// The rest of the paragraph, as written.
        text: String,
        span: Span,
    },
    /// Text outside the POD blocks, normally Perl source, without surrounding
    /// blank lines.
    NonPod {
        content: String,
        span: Span,
    },
}

/// One `=item` of a [`Block::List`].
#[derive(Debug, Clone, PartialEq)]
pub struct ListItem {
    /// The marker as written: `*`, `1.`, `1`, or empty. An `=item` with
    /// anything else is text, on an item with no marker.
    pub marker: String,
    /// Whether the first block is a paragraph on the `=item` line itself, as
    /// in `=item * text`.
    pub inline: bool,
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// One `=item term` of a definition list and the blocks that follow it.
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionItem {
    pub term: Vec<Inline>,
    pub desc: Vec<Block>,
    pub span: Span,
}

impl Block {
    /// Reset every span in the block.
    pub fn strip_spans(mut self) -> Self {
        self.clear_spans();
        self
    }

    fn clear_spans(&mut self) {
        let mut todo = vec![self];
        while let Some(block) = todo.pop() {
            match block {
                Block::Heading { inlines, span, .. } | Block::Paragraph { inlines, span } => {
                    *span = Span::NONE;
                    clear_inline_spans(inlines);
                }
                Block::List { items, span, .. } => {
                    *span = Span::NONE;
                    for item in items {
                        item.span = Span::NONE;
                        todo.extend(&mut item.blocks);
                    }
                }
                Block::DefinitionList { items, span, .. } => {
                    *span = Span::NONE;
                    for item in items {
                        item.span = Span::NONE;
                        clear_inline_spans(&mut item.term);
                        todo.extend(&mut item.desc);
                    }
                }
                Block::BlockQuote { blocks, span, .. } | Block::Region { blocks, span, .. } => {
                    *span = Span::NONE;
                    todo.extend(blocks);
                }
                Block::CodeBlock { span, .. }
                | Block::RawBlock { span, .. }
                | Block::ForBlock { span, .. }
                | Block::Encoding { span, .. }
                | Block::Command { span, .. }
                | Block::NonPod { span, .. } => *span = Span::NONE,
            }
        }
    }
}

fn clear_inline_spans(inlines: &mut [Inline]) {
    let mut todo: Vec<&mut Inline> = inlines.iter_mut().collect();
    while let Some(inline) = todo.pop() {
        match inline {
            Inline::Text(_, span) | Inline::Entity(_, span) => *span = Span::NONE,
            Inline::Format { inlines, span, .. } => {
                *span = Span::NONE;
                todo.extend(inlines);
            }
            Inline::Link { text, span, .. } => {
                *span = Span::NONE;
                todo.extend(text.iter_mut().flatten());
            }
        }
    }
}

/// The letter of a formatting code, other than `E` and `L`, which have their
/// own [`Inline`] variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormatCode {
    /// `B<...>`
    Bold,
    /// `I<...>`
    Italic,
    /// `U<...>`
    Underline,
    /// `C<...>`
    Code,
    /// `F<...>`
    Filename,
    /// `S<...>`: spaces in the content don't break.
    NonBreaking,
    /// `X<...>`: an index entry, not rendered.
    Index,
    /// `Z<>`: nothing. Content is an error and isn't rendered.
    Null,
    /// A letter POD doesn't define, or a malformed `E<...>` or nested
    /// `L<...>`. Rendered as written.
    Unknown(char),
}

impl FormatCode {
    /// The code for an ASCII capital letter.
    pub fn from_letter(letter: char) -> Self {
        match letter {
            'B' => FormatCode::Bold,
            'I' => FormatCode::Italic,
            'U' => FormatCode::Underline,
            'C' => FormatCode::Code,
            'F' => FormatCode::Filename,
            'S' => FormatCode::NonBreaking,
            'X' => FormatCode::Index,
            'Z' => FormatCode::Null,
            other => FormatCode::Unknown(other),
        }
    }

    pub fn letter(self) -> char {
        match self {
            FormatCode::Bold => 'B',
            FormatCode::Italic => 'I',
            FormatCode::Underline => 'U',
            FormatCode::Code => 'C',
            FormatCode::Filename => 'F',
            FormatCode::NonBreaking => 'S',
            FormatCode::Index => 'X',
            FormatCode::Null => 'Z',
            FormatCode::Unknown(letter) => letter,
        }
    }
}

/// Inline element.
///
/// `brackets` is the number of angle brackets delimiting a code: 1 for
/// `B<x>`, 2 for `B<< x >>`.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Literal text, with each run of whitespace reduced to one space.
    Text(String, Span),
    Format {
        code: FormatCode,
        brackets: usize,
        inlines: Vec<Inline>,
        span: Span,
    },
    Link {
        /// The part before `|`, or `None` if there is no `|`.
        text: Option<Vec<Inline>>,
        /// The source of the part after `|`, with its escapes and codes
        /// unexpanded. [`LinkTarget::parse`] interprets it and
        /// [`LinkTarget::escape`] produces it.
        target: String,
        brackets: usize,
        span: Span,
    },
    /// `E<name>`, holding the name or number as written. See
    /// [`resolve_entity`].
    Entity(String, Span),
}

impl Inline {
    /// Reset every span in the inline.
    pub fn strip_spans(mut self) -> Self {
        clear_inline_spans(std::slice::from_mut(&mut self));
        self
    }

    fn children_mut(&mut self) -> Option<&mut Vec<Inline>> {
        match self {
            Inline::Format { inlines, .. } => Some(inlines),
            Inline::Link { text, .. } => text.as_mut(),
            Inline::Text(..) | Inline::Entity(..) => None,
        }
    }
}

/// The text an `E<name>` code renders as. An unknown name renders as its
/// source, as perlpodspec suggests.
pub fn entity_text(name: &str) -> Cow<'static, str> {
    match resolve_entity(name) {
        Some(c) => Cow::Owned(c.to_string()),
        None => Cow::Owned(format!("E<{name}>")),
    }
}

/// The rendered text of a slice of inlines. Index entries and `Z<>` render as
/// nothing, and a link without text renders as perlpodspec's inferred text.
pub fn collect_inline_text(inlines: &[Inline]) -> String {
    enum Step<'a> {
        Visit(&'a Inline),
        Close,
    }
    let mut out = String::new();
    let mut todo: Vec<Step> = inlines.iter().rev().map(Step::Visit).collect();
    while let Some(step) = todo.pop() {
        let inline = match step {
            Step::Visit(inline) => inline,
            Step::Close => {
                out.push('>');
                continue;
            }
        };
        match inline {
            Inline::Text(s, _) => out.push_str(s),
            Inline::Entity(name, _) => out.push_str(&entity_text(name)),
            Inline::Format { code, inlines, .. } => match code {
                FormatCode::Index | FormatCode::Null => {}
                FormatCode::Unknown(letter) => {
                    out.push(*letter);
                    out.push('<');
                    todo.push(Step::Close);
                    todo.extend(inlines.iter().rev().map(Step::Visit));
                }
                _ => todo.extend(inlines.iter().rev().map(Step::Visit)),
            },
            Inline::Link { text, target, .. } => match text {
                Some(text) if !text.is_empty() => {
                    todo.extend(text.iter().rev().map(Step::Visit));
                }
                _ => out.push_str(&LinkTarget::parse(target).inferred_text()),
            },
        }
    }
    out
}
