//! Types shared by the AST and the event stream.

pub use commonmark_fmt::{
    CodeBlockStyle, ColumnAlignment, EmphasisMarker, FrontMatterKind, HardBreakStyle, HeadingStyle,
    LinkDef, LinkKind, ListKind, OrderedMarker, ThematicBreakMarker,
};
use rescribe_format_api::Span;

/// How the metadata block is delimited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum MetadataStyle {
    /// There is no metadata.
    #[default]
    None,
    /// `Key: value` lines alone.
    Bare,
    /// `Key: value` lines between `---` lines.
    Delimited,
}

/// A `Key: value` metadata entry.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct MetadataEntry {
    pub key: String,
    /// The lines of the value, trimmed and separated by `\n`.
    pub value: String,
    pub span: Span,
}

/// What a bracketed construct is, which the character after its `[` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum NoteKind {
    /// `#`
    Citation,
    /// `?`
    Glossary,
    /// `>`
    Abbreviation,
    /// `%`: the value of a metadata key. Can't be defined with
    /// `[%key]: value`.
    Variable,
}

impl NoteKind {
    pub fn sigil(self) -> char {
        match self {
            NoteKind::Citation => '#',
            NoteKind::Glossary => '?',
            NoteKind::Abbreviation => '>',
            NoteKind::Variable => '%',
        }
    }

    #[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
    pub(crate) fn from_sigil(c: char) -> Option<NoteKind> {
        match c {
            '#' => Some(NoteKind::Citation),
            '?' => Some(NoteKind::Glossary),
            '>' => Some(NoteKind::Abbreviation),
            '%' => Some(NoteKind::Variable),
            _ => None,
        }
    }
}

/// How a superscript or subscript is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum ScriptStyle {
    /// `x^2^`
    Delimited,
    /// `x^2`, up to the first character that isn't alphanumeric.
    Bare,
}

/// How math is delimited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum MathStyle {
    /// `$x$` or `$$x$$`
    #[default]
    Dollars,
    /// `\\(x\\)` or `\\[x\\]`
    Backslashes,
}
