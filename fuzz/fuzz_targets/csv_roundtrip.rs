#![no_main]
//! CSV roundtrip fuzz target.
//!
//! Direction: arbitrary CsvDoc → emit → parse → strip_spans → assert equal

use arbitrary::Arbitrary;
use csv_fmt::{Cell, CsvDoc, Delimiter, LineEnding, Row, Span};
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct FuzzRow {
    cells: Vec<String>,
    line_ending: u8,
}

fuzz_target!(|input: (bool, u8, Vec<FuzzRow>)| {
    let (bom, delimiter, rows) = input;
    let delimiter = Delimiter::new(delimiter).unwrap_or_default();
    let doc = CsvDoc {
        rows: rows
            .into_iter()
            .map(|row| Row {
                cells: row
                    .cells
                    .into_iter()
                    .map(|value| Cell {
                        value,
                        ..Cell::default()
                    })
                    .collect(),
                // A CR before a blank row ending in LF would read as CRLF.
                line_ending: match row.line_ending % 2 {
                    0 => LineEnding::Lf,
                    _ => LineEnding::CrLf,
                },
                span: Span::NONE,
            })
            .collect(),
        delimiter,
        bom,
        span: Span::NONE,
    };
    let text = csv_fmt::emit(&doc);
    let mut parsed = csv_fmt::parse_with_delimiter(&text, delimiter).0.strip_spans();
    // The writer quotes cells that need it.
    for cell in parsed.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.quoted = false;
    }
    assert_eq!(doc, parsed, "emitted: {text:?}");
});
