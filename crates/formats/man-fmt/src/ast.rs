//! Man page AST types.
//!
//! The tree follows the source closely enough that emitting it reproduces every
//! macro call, line break and escape sequence that has a meaning. Three things
//! are normalized: runs of blank lines (all equal to one paragraph separator),
//! font selection escapes (`\fP`, `\f[B]`, `.ft B` all become the style they
//! select), and the quoting of macro arguments.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed man page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ManDoc {
    /// First argument of `.TH`; `None` if the page has no `.TH`.
    pub title: Option<String>,
    pub section: Option<String>,
    pub date: Option<String>,
    pub source: Option<String>,
    pub manual: Option<String>,
    /// Arguments of `.TH` past the fifth, which troff ignores.
    pub extra: Vec<String>,
    /// Number of `blocks` that come before the `.TH` line, usually license
    /// comments. Meaningless without a `.TH`.
    pub header_index: usize,
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl ManDoc {
    /// Whether the page has a `.TH` line.
    pub fn has_header(&self) -> bool {
        self.title.is_some()
            || self.section.is_some()
            || self.date.is_some()
            || self.source.is_some()
            || self.manual.is_some()
            || !self.extra.is_empty()
    }

    /// Return a copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        doc.blocks.iter_mut().for_each(Block::clear_spans);
        doc
    }
}

/// The macro that opened a paragraph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ParagraphForm {
    /// No macro: text at the start of a section, or after a blank line.
    #[default]
    Implicit,
    Pp,
    P,
    Lp,
    /// `.HP`, a hanging paragraph.
    Hp,
}

impl ParagraphForm {
    /// The macro, if there is one.
    pub fn name(self) -> Option<&'static str> {
        match self {
            Self::Implicit => None,
            Self::Pp => Some("PP"),
            Self::P => Some("P"),
            Self::Lp => Some("LP"),
            Self::Hp => Some("HP"),
        }
    }
}

/// The macro that opened a definition list item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TagForm {
    #[default]
    Tp,
    /// `.TQ` where there is no bare `.TP` tag for it to add to.
    Tq,
    Ip,
}

/// Block-level element.
///
/// `indent`, `distance` and `marker` hold the macro argument as written.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading {
        /// 1 for `.SH`, 2 for `.SS`.
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// May be empty: a `.PP` followed by a display still ends the list before it.
    Paragraph {
        form: ParagraphForm,
        indent: Option<String>,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `.IP` without a tag.
    IndentedParagraph {
        indent: Option<String>,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `.nf` … `.fi`. Each source line break is a [`Inline::SoftBreak`]. If there
    /// are paragraph macros in between, there's a block for each part.
    CodeBlock { inlines: Vec<Inline>, span: Span },
    /// `.EX` … `.EE`, with content as in [`Block::CodeBlock`].
    ExampleBlock { inlines: Vec<Inline>, span: Span },
    /// `.RS` … `.RE`.
    Inset {
        indent: Option<String>,
        blocks: Vec<Block>,
        span: Span,
    },
    /// Consecutive `.IP` paragraphs whose tags are bullets or ascending numbers.
    List {
        ordered: bool,
        items: Vec<ListItem>,
        span: Span,
    },
    /// Consecutive `.TP` or tagged `.IP` paragraphs.
    DefinitionList {
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `.SY` … `.YS`. The first inline is the [`InlineMacro::Sy`] call.
    Synopsis { inlines: Vec<Inline>, span: Span },
    /// `.sp`
    VerticalSpace {
        distance: Option<String>,
        span: Span,
    },
    /// A line drawn across the page: `\l'\n(.lu'` alone on its line.
    HorizontalRule { span: Span },
    Comment {
        text: String,
        /// Written `'\"`, which marks a preprocessor hint on the first line.
        hint: bool,
        span: Span,
    },
    /// Requests, macro definitions, conditionals and preprocessor input,
    /// verbatim and without the final newline.
    Raw { source: String, span: Span },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListItem {
    pub marker: String,
    pub indent: Option<String>,
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionItem {
    pub form: TagForm,
    pub indent: Option<String>,
    /// More than one when `.TQ` adds tags.
    pub terms: Vec<DefinitionTerm>,
    pub blocks: Vec<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionTerm {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

/// The macro that made a link.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LinkForm {
    /// `.UR` … `.UE`
    #[default]
    Ur,
    /// `.MT` … `.ME`, whose URL is a mail address without `mailto:`.
    Mt,
    /// `.URL url text trailing`, from groff's www macros.
    Url,
}

/// A macro that sets its arguments inline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineMacro {
    B,
    I,
    Sm,
    Sb,
    Bi,
    Br,
    Ib,
    Ir,
    Rb,
    Ri,
    /// `.OP option [argument]`, set as `[option argument]`.
    Op,
    /// `.MR page [section [trailing]]`, set as `page(section)trailing`.
    Mr,
    /// `.SY keyword [suffix]`
    Sy,
}

impl InlineMacro {
    pub fn name(self) -> &'static str {
        match self {
            Self::B => "B",
            Self::I => "I",
            Self::Sm => "SM",
            Self::Sb => "SB",
            Self::Bi => "BI",
            Self::Br => "BR",
            Self::Ib => "IB",
            Self::Ir => "IR",
            Self::Rb => "RB",
            Self::Ri => "RI",
            Self::Op => "OP",
            Self::Mr => "MR",
            Self::Sy => "SY",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "B" => Self::B,
            "I" => Self::I,
            "SM" => Self::Sm,
            "SB" => Self::Sb,
            "BI" => Self::Bi,
            "BR" => Self::Br,
            "IB" => Self::Ib,
            "IR" => Self::Ir,
            "RB" => Self::Rb,
            "RI" => Self::Ri,
            "OP" => Self::Op,
            "MR" => Self::Mr,
            "SY" => Self::Sy,
            _ => return None,
        })
    }

    /// Whether the arguments are joined with spaces into one, and may come from
    /// the next line instead.
    pub(crate) fn joins_args(self) -> bool {
        matches!(self, Self::B | Self::I | Self::Sm | Self::Sb)
    }

    /// How many arguments it prints. groff ignores the rest.
    pub(crate) fn max_args(self) -> usize {
        match self {
            Self::Op | Self::Sy => 2,
            Self::Mr => 3,
            _ => usize::MAX,
        }
    }

    /// Whether the font from before the macro is selected after it, instead of
    /// roman.
    pub(crate) fn keeps_font(self, args: usize) -> bool {
        self == Self::Mr && args == 1
    }

    /// Bold and italic at the start of argument `index`. Doesn't apply to `.SM`,
    /// which keeps the font.
    pub(crate) fn base(self, index: usize) -> (bool, bool) {
        const R: (bool, bool) = (false, false);
        const B: (bool, bool) = (true, false);
        const I: (bool, bool) = (false, true);
        let pair = match self {
            Self::B | Self::Sb | Self::Sy => [B, B],
            Self::I => [I, I],
            Self::Sm => [R, R],
            Self::Bi | Self::Op => [B, I],
            Self::Br => [B, R],
            Self::Ib => [I, B],
            Self::Ir => [I, R],
            Self::Rb => [R, B],
            Self::Ri => [R, I],
            Self::Mr => return if index == 0 { I } else { R },
        };
        pair[index % 2]
    }
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    /// An escape sequence that isn't a font change. `text` is what it prints,
    /// empty if that has no Unicode equivalent.
    Escape {
        source: String,
        text: String,
        span: Span,
    },
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    /// Text in a constant-width font, on one line, with escapes decoded.
    Code(String, Span),
    /// Text between `\u` and `\d`.
    Superscript(Vec<Inline>, Span),
    /// Text between `\d` and `\u`.
    Subscript(Vec<Inline>, Span),
    Link {
        form: LinkForm,
        url: String,
        children: Vec<Inline>,
        /// The argument of `.UE`, set right after the link.
        trailing: Vec<Inline>,
        span: Span,
    },
    /// A macro call on a line of its own. The arguments contain the styles the
    /// macro applies: `.BR a b` has the arguments `[Bold([a])]` and `[b]`.
    ///
    /// `.B`, `.I`, `.SM` and `.SB` can apply to the macro on the next line, which
    /// is then the only thing in their argument.
    Macro {
        name: InlineMacro,
        args: Vec<Vec<Inline>>,
        span: Span,
    },
    /// The end of an input line: a space in filled text, a line break in
    /// [`Block::CodeBlock`] and [`Block::ExampleBlock`]. A blank line before the
    /// text of a tag or heading isn't represented.
    SoftBreak(Span),
    /// `.br`
    LineBreak(Span),
    /// `\c`: the next input line continues this one without a space.
    LineJoin(Span),
    Comment {
        text: String,
        /// On a control line of its own (`.\"`) rather than at the end of a line.
        own_line: bool,
        span: Span,
    },
    /// Whole control lines, as in [`Block::Raw`], that don't end the paragraph.
    Raw {
        source: String,
        span: Span,
    },
}

impl Block {
    pub fn strip_spans(&self) -> Self {
        let mut block = self.clone();
        block.clear_spans();
        block
    }

    fn clear_spans(&mut self) {
        match self {
            Block::Heading { inlines, span, .. }
            | Block::Paragraph { inlines, span, .. }
            | Block::IndentedParagraph { inlines, span, .. }
            | Block::CodeBlock { inlines, span }
            | Block::ExampleBlock { inlines, span }
            | Block::Synopsis { inlines, span } => {
                *span = Span::NONE;
                inlines.iter_mut().for_each(Inline::clear_spans);
            }
            Block::Inset { blocks, span, .. } => {
                *span = Span::NONE;
                blocks.iter_mut().for_each(Block::clear_spans);
            }
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    item.blocks.iter_mut().for_each(Block::clear_spans);
                }
            }
            Block::DefinitionList { items, span } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    for term in &mut item.terms {
                        term.span = Span::NONE;
                        term.inlines.iter_mut().for_each(Inline::clear_spans);
                    }
                    item.blocks.iter_mut().for_each(Block::clear_spans);
                }
            }
            Block::VerticalSpace { span, .. }
            | Block::HorizontalRule { span }
            | Block::Comment { span, .. }
            | Block::Raw { span, .. } => *span = Span::NONE,
        }
    }
}

impl Inline {
    pub fn strip_spans(&self) -> Self {
        let mut inline = self.clone();
        inline.clear_spans();
        inline
    }

    fn clear_spans(&mut self) {
        match self {
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::Superscript(children, span)
            | Inline::Subscript(children, span) => {
                *span = Span::NONE;
                children.iter_mut().for_each(Inline::clear_spans);
            }
            Inline::Link {
                children,
                trailing,
                span,
                ..
            } => {
                *span = Span::NONE;
                children.iter_mut().for_each(Inline::clear_spans);
                trailing.iter_mut().for_each(Inline::clear_spans);
            }
            Inline::Macro { args, span, .. } => {
                *span = Span::NONE;
                args.iter_mut().flatten().for_each(Inline::clear_spans);
            }
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Escape { span, .. }
            | Inline::SoftBreak(span)
            | Inline::LineBreak(span)
            | Inline::LineJoin(span)
            | Inline::Comment { span, .. }
            | Inline::Raw { span, .. } => *span = Span::NONE,
        }
    }

    /// Inlines that print `text`, with an escape sequence for every character
    /// that troff would otherwise interpret or typeset as a different one.
    pub fn from_plain_text(text: &str) -> Vec<Inline> {
        let mut out = Vec::new();
        let mut run = 0;
        if text.starts_with(['.', '\'']) {
            out.push(Self::escape("\\&", ""));
        }
        for (i, c) in text.char_indices() {
            let inline = match c {
                '\n' => Inline::SoftBreak(Span::NONE),
                '\\' => Self::escape("\\e", "\\"),
                '-' => Self::escape("\\-", "-"),
                '\'' => Self::escape("\\(aq", "'"),
                '`' => Self::escape("\\(ga", "`"),
                '^' => Self::escape("\\(ha", "^"),
                '~' => Self::escape("\\(ti", "~"),
                '\u{a0}' => Self::escape("\\~", "\u{a0}"),
                _ => continue,
            };
            if run < i {
                out.push(Inline::Text(text[run..i].to_string(), Span::NONE));
            }
            out.push(inline);
            run = i + c.len_utf8();
        }
        if run < text.len() {
            out.push(Inline::Text(text[run..].to_string(), Span::NONE));
        }
        out
    }

    fn escape(source: &str, text: &str) -> Inline {
        Inline::Escape {
            source: source.to_string(),
            text: text.to_string(),
            span: Span::NONE,
        }
    }
}
