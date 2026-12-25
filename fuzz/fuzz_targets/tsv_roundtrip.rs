#![no_main]
//! TSV roundtrip fuzz target.
//!
//! Direction: arbitrary TsvDoc → emit → parse → strip_spans → assert equal

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use tsv_fmt::{Cell, LineEnding, Row, Span, TsvDoc};

#[derive(Arbitrary, Debug)]
struct FuzzRow {
    first: String,
    rest: Vec<String>,
    line_ending: u8,
}

/// TSV cannot represent tabs and line breaks in a cell, nor U+FEFF at the
/// start of a document.
fn cell(value: String) -> Cell {
    Cell {
        value: value.replace(['\t', '\r', '\n', '\u{feff}'], ""),
        span: Span::NONE,
    }
}

fuzz_target!(|input: (bool, Vec<FuzzRow>)| {
    let (bom, rows) = input;
    let doc = TsvDoc {
        rows: rows
            .into_iter()
            .map(|row| Row {
                cells: std::iter::once(row.first).chain(row.rest).map(cell).collect(),
                // A CR before an empty row ending in LF would read as CRLF.
                line_ending: if row.line_ending % 2 == 0 {
                    LineEnding::Lf
                } else {
                    LineEnding::CrLf
                },
                span: Span::NONE,
            })
            .collect(),
        bom,
        span: Span::NONE,
    };
    let text = tsv_fmt::emit(&doc);
    let parsed = tsv_fmt::parse(&text).0.strip_spans();
    assert_eq!(doc, parsed, "emitted: {text:?}");
});
