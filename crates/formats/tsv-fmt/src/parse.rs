//! TSV AST parser.

use crate::ast::{Cell, Diagnostic, LineEnding, Row, Severity, Span, TsvDoc};
use crate::scan::{Scanner, Sink};

/// Parse TSV input into a [`TsvDoc`]. Infallible.
pub fn parse<I: AsRef<[u8]> + ?Sized>(input: &I) -> (TsvDoc, Vec<Diagnostic>) {
    let input = input.as_ref();
    let mut scanner = Scanner::new();
    let mut builder = Builder {
        input,
        doc: TsvDoc {
            span: Span::new(0, input.len()),
            ..TsvDoc::default()
        },
        row: Row::default(),
        columns: None,
        diagnostics: Vec::new(),
    };
    while scanner.advance(input, true, &mut builder) {}
    (builder.doc, builder.diagnostics)
}

struct Builder<'a> {
    input: &'a [u8],
    doc: TsvDoc,
    row: Row,
    /// Fields in the first row; every record must have as many.
    columns: Option<usize>,
    diagnostics: Vec<Diagnostic>,
}

impl Sink for Builder<'_> {
    fn start_document(&mut self, bom: bool) {
        self.doc.bom = bom;
    }

    fn start_row(&mut self, start: usize) {
        self.row.span.start = start;
    }

    fn field(&mut self, start: usize, end: usize) {
        let span = Span::new(start, end);
        let raw = &self.input[start..end];
        if std::str::from_utf8(raw).is_err() {
            self.diagnostics.push(
                Diagnostic::new(Severity::Error, "invalid UTF-8 was replaced with U+FFFD")
                    .with_span(span)
                    .with_code("tsv::invalid-utf8"),
            );
        }
        self.row.cells.push(Cell {
            value: String::from_utf8_lossy(raw).into_owned(),
            span,
        });
    }

    fn end_row(&mut self, ending: LineEnding, end: usize) {
        let mut row = std::mem::take(&mut self.row);
        row.line_ending = ending;
        row.span.end = end;
        let count = row.cells.len();
        let expected = *self.columns.get_or_insert(count);
        if count != expected {
            self.diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    format!("row has {count} fields, the first row has {expected}"),
                )
                .with_span(row.span)
                .with_code("tsv::field-count"),
            );
        }
        self.doc.rows.push(row);
    }

    fn end_document(&mut self) {}
}
