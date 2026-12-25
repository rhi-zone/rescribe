//! CSV AST emitter.

use crate::ast::CsvDoc;
use crate::events::Event;
use crate::writer::Writer;
use std::borrow::Cow;

/// Convert a [`CsvDoc`] into CSV text.
pub fn emit(doc: &CsvDoc) -> String {
    // The writer only ever passes on whole `str`s and ASCII bytes.
    String::from_utf8(emit_bytes(doc)).expect("CSV output is UTF-8")
}

pub(crate) fn emit_bytes(doc: &CsvDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::StartDocument {
        delimiter: doc.delimiter,
        bom: doc.bom,
    });
    for row in &doc.rows {
        writer.write_event(Event::StartRow);
        for cell in &row.cells {
            writer.write_event(Event::Cell {
                value: Cow::Borrowed(&cell.value),
                quoted: cell.quoted,
            });
        }
        writer.write_event(Event::EndRow {
            line_ending: row.line_ending,
        });
    }
    writer.write_event(Event::EndDocument);
    writer.finish()
}
