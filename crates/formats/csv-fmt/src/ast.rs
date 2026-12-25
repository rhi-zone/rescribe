//! CSV AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The byte separating the fields of a row.
///
/// RFC 4180 defines the comma; the other constants are the common variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Delimiter(u8);

impl Delimiter {
    pub const COMMA: Self = Self(b',');
    pub const SEMICOLON: Self = Self(b';');
    pub const TAB: Self = Self(b'\t');
    pub const PIPE: Self = Self(b'|');

    /// `None` for bytes that cannot delimit fields: non-ASCII bytes (they
    /// would split UTF-8 sequences), `"`, CR and LF.
    pub const fn new(byte: u8) -> Option<Self> {
        if byte.is_ascii() && !matches!(byte, b'"' | b'\r' | b'\n') {
            Some(Self(byte))
        } else {
            None
        }
    }

    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

impl Default for Delimiter {
    fn default() -> Self {
        Self::COMMA
    }
}

/// How a row ends in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
    /// A blank row ending in `Lf` cannot follow: the two would read as `CrLf`.
    Cr,
    /// End of input. The writer only honors this on the last row.
    None,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
            LineEnding::None => "",
        }
    }
}

/// A parsed CSV document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CsvDoc {
    pub rows: Vec<Row>,
    pub delimiter: Delimiter,
    /// Whether the input starts with a UTF-8 byte order mark.
    pub bom: bool,
    pub span: Span,
}

impl CsvDoc {
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for row in &mut self.rows {
            row.span = Span::NONE;
            for cell in &mut row.cells {
                cell.span = Span::NONE;
            }
        }
        self
    }
}

/// A single row in a CSV document.
///
/// A blank line is a row without cells; a row holding one empty cell is
/// written `""`, which keeps the two apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub line_ending: LineEnding,
    /// Includes the line ending.
    pub span: Span,
}

/// A single cell in a CSV row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    /// The field's text, with enclosing quotes removed and `""` decoded.
    pub value: String,
    /// Whether the field is enclosed in quotes. The writer also quotes a cell
    /// with `quoted: false` when its value would not survive bare.
    pub quoted: bool,
    /// Includes the quotes, not the delimiter. Empty for an empty field.
    pub span: Span,
}

impl Cell {
    /// A cell that is quoted if RFC 4180 (section 2, rules 5 and 6) forbids
    /// writing `value` bare.
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        Cell {
            quoted: value.contains(['"', ',', '\r', '\n']),
            value,
            span: Span::NONE,
        }
    }
}
