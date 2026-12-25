//! RIS AST emitter.

use crate::ast::{RisDoc, StrayLine};
use crate::events::Event;
use crate::writer::Writer;
use std::borrow::Cow;

/// Emit a [`RisDoc`] as RIS text.
pub fn emit(doc: &RisDoc) -> String {
    // The writer only ever passes on whole `str`s.
    String::from_utf8(emit_bytes(doc)).expect("RIS output is UTF-8")
}

pub(crate) fn emit_bytes(doc: &RisDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::StartDocument {
        bom: doc.bom,
        line_ending: doc.line_ending,
    });
    let stray = |writer: &mut Writer<Vec<u8>>, lines: &[StrayLine]| {
        for line in lines {
            writer.write_event(Event::Stray(Cow::Borrowed(&line.text)));
        }
    };
    for entry in &doc.entries {
        stray(&mut writer, &entry.leading);
        writer.write_event(Event::StartEntry {
            entry_type: Cow::Borrowed(&entry.entry_type),
        });
        for field in &entry.fields {
            writer.write_event(Event::Field {
                tag: Cow::Borrowed(&field.tag),
                value: Cow::Borrowed(&field.value),
            });
        }
        writer.write_event(Event::EndEntry);
    }
    stray(&mut writer, &doc.trailing);
    writer.write_event(Event::EndDocument);
    writer.finish()
}
