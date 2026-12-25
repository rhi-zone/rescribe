//! Texinfo emitter for whole documents.

use crate::ast::TexinfoDoc;
use crate::sink::EventSink;
use crate::walk::walk;
use crate::writer::Writer;

/// Emit a [`TexinfoDoc`] as Texinfo source.
///
/// Writes what the tree holds and nothing else: a document meant for `texi2any` needs its
/// `\input texinfo` and `@bye` directives, as the parser gives for a file that has them.
pub fn emit(doc: &TexinfoDoc) -> String {
    let mut writer = Writer::new(Vec::new());
    walk(
        &doc.blocks,
        &mut EventSink(|event| writer.write_event(event)),
    );
    // The writer only ever writes whole `str`s.
    String::from_utf8(writer.finish()).unwrap_or_default()
}
