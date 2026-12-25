//! `emit`: the streaming writer driven by a walk over the AST.

use crate::ast::CreoleDoc;
pub use crate::ast::collect_inline_text;
use crate::events::DocEvents;
use crate::writer::Writer;

pub(crate) fn build(doc: &CreoleDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    for event in DocEvents::new(doc) {
        writer.write_event(event);
    }
    writer.finish()
}
