//! TSV AST types.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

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

/// A parsed TSV document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TsvDoc {
    pub rows: Vec<Row>,
    /// Whether the input starts with a UTF-8 byte order mark.
    pub bom: bool,
    pub span: Span,
}

impl TsvDoc {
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

/// A single row in a TSV document.
///
/// Parsed rows have at least one cell: a blank line is one empty cell. A row
/// without cells is written as a blank line too.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub line_ending: LineEnding,
    /// Includes the line ending.
    pub span: Span,
}

/// A single cell in a TSV row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    /// The field, verbatim. TSV cannot represent tabs, CR or LF in a field;
    /// the writer replaces each with a space.
    ///
    /// U+FEFF at the start of a document without [`TsvDoc::bom`] reads back as
    /// a byte order mark, for lack of any way to escape it.
    pub value: String,
    /// Empty for an empty field.
    pub span: Span,
}
