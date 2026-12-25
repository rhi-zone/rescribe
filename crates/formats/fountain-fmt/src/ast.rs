//! Fountain AST types.

/// Byte range in the original source input.
pub use rescribe_format_api::Span;

/// Parsing is infallible: malformed constructs are kept as text and reported
/// as a [`Diagnostic`].
pub use rescribe_format_api::{Diagnostic, Severity};

/// A parsed Fountain document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FountainDoc {
    /// Empty lines before the title page. Without a title page, they are the
    /// first block's `blank_lines`.
    pub leading_blank_lines: usize,
    /// Title page fields, in source order. Empty when there is no title page.
    pub title_page: Vec<TitleField>,
    pub blocks: Vec<Block>,
    /// Empty lines after the last block (or after the title page, if there are
    /// no blocks).
    pub trailing_blank_lines: usize,
    pub span: Span,
}

/// One `key: value` entry of the title page.
///
/// Any key is allowed, but a document only has a title page if one of its keys
/// is `Title`, `Credit`, `Author`, `Authors`, `Source`, `Draft date`, `Contact`,
/// `Copyright` or `Notes`, in any case. Otherwise an opening line such as
/// `FADE IN:` would be one. Fields without any of these are written, but read
/// back as action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleField {
    /// The key as written, without the colon.
    pub key: String,
    /// The text on the key's line, then each indented line below it, separated
    /// by `\n`. It starts with `\n` when the value begins on the line below the
    /// key. Emphasis markers are left as written.
    pub value: String,
    pub span: Span,
}

/// A block-level element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    /// Empty lines between this block and whatever precedes it. Fountain treats
    /// vertical whitespace as intentional. The writer adds an empty line where
    /// a block would otherwise be read as something else, and leaves out those
    /// that would end a dialogue early.
    pub blank_lines: usize,
    pub span: Span,
}

impl Block {
    /// A block set off by one empty line, with no source position.
    pub fn new(kind: BlockKind) -> Self {
        Block {
            kind,
            blank_lines: 1,
            span: Span::NONE,
        }
    }

    /// A block directly below the preceding line, with no source position.
    pub fn adjacent(kind: BlockKind) -> Self {
        Block {
            blank_lines: 0,
            ..Block::new(kind)
        }
    }
}

/// `forced` records that the source used the element's forcing prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// `INT. HOUSE - DAY #1A#`, or forced with `.`
    ///
    /// An unforced heading needs an empty line above and below it, or an element
    /// that isn't printed (a boneyard, note, section or synopsis), a page break,
    /// or the start or end of the document. With text directly below, it is
    /// action. A forced heading is one wherever it is. The syntax page doesn't
    /// settle that, and some other parsers require the empty line there too.
    ///
    /// The content has to start with a letter or digit. Fountain can't express
    /// other headings: `.(` or `.**` start an action.
    SceneHeading {
        content: Vec<Inline>,
        /// The scene number, without its `#` delimiters.
        number: Option<String>,
        /// Notes and boneyards after the scene number, with the whitespace
        /// before them. Without a number they are part of the content.
        trailing: Vec<Inline>,
        forced: bool,
    },
    /// Consecutive lines of action, separated by [`Inline::LineBreak`]. Leading
    /// and trailing whitespace is significant. Forced with `!`.
    Action { content: Vec<Inline>, forced: bool },
    /// A character cue including any extension, e.g. `JOHN (V.O.)`. Forced
    /// with `@`.
    Character {
        content: Vec<Inline>,
        forced: bool,
        /// Marked with a trailing `^`: spoken over the preceding dialogue.
        dual: bool,
        /// Notes and boneyards after the `^`, with the whitespace before them.
        /// Without a `^` they are part of the content.
        trailing: Vec<Inline>,
    },
    /// Consecutive lines of dialogue, separated by [`Inline::LineBreak`].
    Dialogue { content: Vec<Inline> },
    /// A parenthetical direction. The content includes the parentheses.
    Parenthetical { content: Vec<Inline> },
    /// `CUT TO:`, or forced with `>`
    Transition { content: Vec<Inline>, forced: bool },
    /// `> text <`
    Centered {
        content: Vec<Inline>,
        /// Notes and boneyards after the `<`, with the whitespace before them.
        trailing: Vec<Inline>,
    },
    /// `~text`
    Lyric { content: Vec<Inline> },
    /// `[[text]]` on lines of its own. The text is verbatim.
    Note { text: String },
    /// `= text`
    Synopsis { content: Vec<Inline> },
    /// `# text`, nested by the number of `#`
    Section { level: usize, content: Vec<Inline> },
    /// A line of three or more `=`
    PageBreak { equals: usize },
    /// `/*text*/` on lines of its own. The text is verbatim.
    Boneyard {
        text: String,
        /// The next block starts on the line where this one ends.
        same_line: bool,
    },
}

/// An inline element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    /// Text with backslash escapes resolved.
    Text {
        text: String,
        span: Span,
    },
    /// `**text**`
    Bold {
        content: Vec<Inline>,
        span: Span,
    },
    /// `*text*`
    Italic {
        content: Vec<Inline>,
        span: Span,
    },
    /// `_text_`, also inside a word: `john_doe_smith` has `doe` underlined, as in
    /// the original Markdown but not in CommonMark. `\_` is a literal underscore.
    Underline {
        content: Vec<Inline>,
        span: Span,
    },
    /// `[[text]]` within a line. The text is verbatim.
    Note {
        text: String,
        span: Span,
    },
    /// `/*text*/` within a line. The text is verbatim.
    Boneyard {
        text: String,
        span: Span,
    },
    LineBreak {
        span: Span,
    },
}

impl Inline {
    /// Text with no source position.
    pub fn text(text: impl Into<String>) -> Self {
        Inline::Text {
            text: text.into(),
            span: Span::NONE,
        }
    }
}

/// The text of `content` as it appears on the page: without emphasis markers,
/// notes or boneyards, and with line breaks as `\n`.
pub fn plain_text(content: &[Inline]) -> String {
    fn collect(content: &[Inline], out: &mut String) {
        for inline in content {
            match inline {
                Inline::Text { text, .. } => out.push_str(text),
                Inline::Bold { content, .. }
                | Inline::Italic { content, .. }
                | Inline::Underline { content, .. } => collect(content, out),
                Inline::LineBreak { .. } => out.push('\n'),
                Inline::Note { .. } | Inline::Boneyard { .. } => {}
            }
        }
    }
    let mut out = String::new();
    collect(content, &mut out);
    out
}

/// The location prefix of a scene heading, normalized: `INT`, `EXT`, `EST`,
/// `INT/EXT` or `I/E`.
pub fn location_type(heading: &str) -> Option<&'static str> {
    crate::scan::scene_prefix(heading)
}

/// The part of a scene heading after its last ` - `, conventionally the time
/// of day.
pub fn time_of_day(heading: &str) -> Option<&str> {
    heading.rsplit_once(" - ").map(|(_, time)| time.trim())
}

/// The first parenthesized extension of a character cue: `V.O.` in
/// `JOHN (V.O.)`.
pub fn character_extension(cue: &str) -> Option<&str> {
    let (_, rest) = cue.split_once('(')?;
    rest.split_once(')').map(|(extension, _)| extension.trim())
}

impl FountainDoc {
    /// A copy of this document with all spans zeroed.
    pub fn strip_spans(&self) -> Self {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        for field in &mut doc.title_page {
            field.span = Span::NONE;
        }
        for block in &mut doc.blocks {
            block.span = Span::NONE;
            match &mut block.kind {
                BlockKind::Action { content, .. }
                | BlockKind::Dialogue { content }
                | BlockKind::Parenthetical { content }
                | BlockKind::Transition { content, .. }
                | BlockKind::Lyric { content }
                | BlockKind::Synopsis { content }
                | BlockKind::Section { content, .. } => strip_inline_spans(content),
                BlockKind::SceneHeading {
                    content, trailing, ..
                }
                | BlockKind::Character {
                    content, trailing, ..
                }
                | BlockKind::Centered { content, trailing } => {
                    strip_inline_spans(content);
                    strip_inline_spans(trailing);
                }
                BlockKind::Note { .. }
                | BlockKind::PageBreak { .. }
                | BlockKind::Boneyard { .. } => {}
            }
        }
        doc
    }
}

fn strip_inline_spans(content: &mut [Inline]) {
    for inline in content {
        match inline {
            Inline::Bold { content, span }
            | Inline::Italic { content, span }
            | Inline::Underline { content, span } => {
                *span = Span::NONE;
                strip_inline_spans(content);
            }
            Inline::Text { span, .. }
            | Inline::Note { span, .. }
            | Inline::Boneyard { span, .. }
            | Inline::LineBreak { span } => *span = Span::NONE,
        }
    }
}
