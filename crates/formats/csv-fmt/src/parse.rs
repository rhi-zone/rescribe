//! CSV AST parser.

use crate::ast::{Cell, CsvDoc, Delimiter, Diagnostic, LineEnding, Row, Severity, Span};
use crate::scan::{Problem, RawField, Scanner, Sink};

/// Parse comma-separated input into a [`CsvDoc`]. Infallible.
pub fn parse<I: AsRef<[u8]> + ?Sized>(input: &I) -> (CsvDoc, Vec<Diagnostic>) {
    parse_with_delimiter(input, Delimiter::COMMA)
}

/// Like [`parse`], for input using another delimiter.
///
/// The delimiter is never guessed: a file split on the wrong one is still
/// written back unchanged.
pub fn parse_with_delimiter<I: AsRef<[u8]> + ?Sized>(
    input: &I,
    delimiter: Delimiter,
) -> (CsvDoc, Vec<Diagnostic>) {
    let input = input.as_ref();
    let mut scanner = Scanner::new(delimiter);
    let mut builder = Builder {
        input,
        doc: CsvDoc {
            delimiter,
            span: Span::new(0, input.len()),
            ..CsvDoc::default()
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
    doc: CsvDoc,
    row: Row,
    /// Fields in the first row that is not blank.
    columns: Option<usize>,
    diagnostics: Vec<Diagnostic>,
}

impl Builder<'_> {
    fn report(
        &mut self,
        severity: Severity,
        code: &'static str,
        message: impl Into<String>,
        span: Span,
    ) {
        self.diagnostics.push(
            Diagnostic::new(severity, message)
                .with_span(span)
                .with_code(code),
        );
    }
}

impl Sink for Builder<'_> {
    fn start_document(&mut self, bom: bool) {
        self.doc.bom = bom;
    }

    fn start_row(&mut self, start: usize) {
        self.row.span.start = start;
    }

    fn field(&mut self, raw: RawField) {
        let field = raw.decode(self.input);
        let span = Span::new(raw.start, raw.end);
        if let Some(problem) = field.quoting {
            let (code, message) = match problem {
                Problem::Unclosed => (
                    "csv::unclosed-quote",
                    "quoted field is not closed; it extends to the end of the input",
                ),
                Problem::TextAfter => (
                    "csv::text-after-quote",
                    "text after the closing quote was joined to the field",
                ),
                Problem::Stray => (
                    "csv::stray-quote",
                    "quote in an unquoted field was kept as text",
                ),
            };
            self.report(Severity::Warning, code, message, span);
        }
        if field.invalid_utf8 {
            self.report(
                Severity::Error,
                "csv::invalid-utf8",
                "invalid UTF-8 was replaced with U+FFFD",
                span,
            );
        }
        self.row.cells.push(Cell {
            value: field.value.into_owned(),
            quoted: field.quoted,
            span,
        });
    }

    fn end_row(&mut self, ending: LineEnding, end: usize) {
        let mut row = std::mem::take(&mut self.row);
        row.line_ending = ending;
        row.span.end = end;
        let count = row.cells.len();
        if count > 0 {
            let expected = *self.columns.get_or_insert(count);
            if count != expected {
                self.report(
                    Severity::Warning,
                    "csv::field-count",
                    format!("row has {count} fields, the first row has {expected}"),
                    row.span,
                );
            }
        }
        self.doc.rows.push(row);
    }

    fn end_document(&mut self) {}
}
