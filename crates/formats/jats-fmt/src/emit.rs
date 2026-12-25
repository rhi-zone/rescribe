//! The builder writer.

use crate::ast::{JatsDoc, Node};
use crate::events::TreeEvents;
use crate::writer::Writer;

pub(crate) fn emit(doc: &JatsDoc) -> Vec<u8> {
    write(doc.to_events())
}

/// Emit part of a document as XML.
pub fn emit_fragment(nodes: &[Node]) -> Vec<u8> {
    write(TreeEvents::of_nodes(nodes))
}

fn write(events: TreeEvents<'_>) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event);
    }
    writer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Attribute, Span, XmlDecl};

    #[test]
    fn emits_element_with_attrs_and_text() {
        let doc = JatsDoc {
            xml_decl: Some(XmlDecl {
                version: "1.0".into(),
                encoding: Some("UTF-8".into()),
                ..XmlDecl::default()
            }),
            nodes: vec![Node::Element {
                name: "p".into(),
                attrs: vec![Attribute::new("role", "a \"note\"")],
                children: vec![Node::Text {
                    content: "Hello & <world>".into(),
                    span: Span::NONE,
                }],
                self_closing: false,
                span: Span::NONE,
            }],
        };
        assert_eq!(
            String::from_utf8(emit(&doc)).unwrap(),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <p role=\"a &quot;note&quot;\">Hello &amp; &lt;world&gt;</p>"
        );
    }
}
