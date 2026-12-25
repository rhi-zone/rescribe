//! The tree writer.

use std::io;

use crate::ast::{Node, TeiDoc};
use crate::events::TreeEvents;
use crate::writer::Writer;

/// Write a tree. What [`Writer`] would refuse is changed instead: names get `_` for the characters
/// that can't be in them, and a comment that contains `-->` or a processing instruction that
/// contains `?>` gets `&gt;` for the `>`. A document with characters that its encoding lacks, where
/// no reference can stand for them, is written and declared as UTF-8.
pub(crate) fn emit(doc: &TeiDoc) -> Vec<u8> {
    write_all(|| TreeEvents::of_doc(doc))
}

/// Write nodes as UTF-8 XML without a document around them.
pub fn emit_fragment(nodes: &[Node]) -> Vec<u8> {
    write_all(|| TreeEvents::of_nodes(nodes))
}

fn write_all<'a>(events: impl Fn() -> TreeEvents<'a>) -> Vec<u8> {
    let write = |only_utf8| -> io::Result<Vec<u8>> {
        let mut writer = Writer::repairing(Vec::new(), only_utf8);
        for event in events() {
            writer.write_event(event)?;
        }
        Ok(writer.finish())
    };
    write(false)
        .or_else(|_| write(true))
        .expect("UTF-8 has every character")
}
