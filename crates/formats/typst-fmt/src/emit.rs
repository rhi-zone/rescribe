//! Builder writer.

use crate::ast::TypstDoc;
use crate::sink::visit;
use crate::writer::Writer;

/// Emit a [`TypstDoc`] as Typst markup.
pub(crate) fn emit(doc: &TypstDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    visit(doc, &mut writer);
    writer.finish()
}
