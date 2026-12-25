//! The tree writer.

use crate::ast::{FictionBook, Node};
use crate::events::TreeEvents;
use crate::writer::Writer;

pub(crate) fn emit(book: &FictionBook) -> Vec<u8> {
    write_all(Writer::lenient(Vec::new()), book.to_events())
}

/// Write part of a document as XML, without the declarations a whole document has.
pub fn fragment_to_xml(nodes: &[Node]) -> String {
    let xml = write_all(Writer::fragment(Vec::new()), TreeEvents::of_nodes(nodes));
    String::from_utf8_lossy(&xml).into_owned()
}

fn write_all(mut writer: Writer<Vec<u8>>, events: TreeEvents<'_>) -> Vec<u8> {
    for event in events {
        writer
            .write_event(event)
            .expect("writing to a Vec doesn't fail");
    }
    writer.finish().expect("writing to a Vec doesn't fail")
}
