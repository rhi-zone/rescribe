//! TSV AST emitter.

use crate::ast::TsvDoc;
use crate::events::Event;
use crate::writer::Writer;
use std::borrow::Cow;

/// Convert a [`TsvDoc`] into TSV text.
pub fn emit(doc: &TsvDoc) -> String {
    // The writer only ever passes on whole `str`s.
    String::from_utf8(emit_bytes(doc)).expect("TSV output is UTF-8")
}

pub(crate) fn emit_bytes(doc: &TsvDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::StartDocument { bom: doc.bom });
    for row in &doc.rows {
        writer.write_event(Event::StartRow);
        for cell in &row.cells {
            writer.write_event(Event::Cell {
                value: Cow::Borrowed(&cell.value),
            });
        }
        writer.write_event(Event::EndRow {
            line_ending: row.line_ending,
        });
    }
    writer.write_event(Event::EndDocument);
    writer.finish()
}
