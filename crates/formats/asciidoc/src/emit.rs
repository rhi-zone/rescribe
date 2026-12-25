//! Writing a tree.

use crate::ast::{AsciiDoc, Diagnostic};
use crate::writer::Writer;

/// Write a document, and report what AsciiDoc has no notation for. Without
/// diagnostics the output reads back as the same document.
pub fn emit_with_diagnostics(doc: &AsciiDoc) -> (Vec<u8>, Vec<Diagnostic>) {
    let mut writer = Writer::new(Vec::new());
    doc.visit_events(&mut |event| writer.write_event(event));
    writer.finish_with_diagnostics()
}
