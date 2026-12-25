//! Builder writer: a whole [`ManDoc`] at once.

use crate::ast::ManDoc;
use crate::events::walk;
use crate::writer::Writer;

/// Write a man page as source.
pub fn emit(doc: &ManDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    walk(doc, &mut |event| writer.write_event(event));
    writer.finish()
}
