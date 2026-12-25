//! The builder writer: serializes a whole AST through [`Writer`].

use crate::ast::{DocBookDoc, Node, Visit, is_empty_tag, walk};
use crate::writer::Writer;

pub(crate) fn emit(doc: &DocBookDoc) -> Vec<u8> {
    emit_checked(doc).0
}

/// Serialize a document, and say what XML couldn't express of it; see
/// [`Writer::problems`].
pub fn emit_checked(doc: &DocBookDoc) -> (Vec<u8>, Vec<String>) {
    let mut writer = Writer::new(Vec::new());
    if let Some(decl) = &doc.xml_decl {
        writer.decl(decl);
    }
    write_nodes(&mut writer, &doc.nodes);
    writer.into_parts()
}

/// Serialize a slice of nodes with no surrounding document, as UTF-8.
pub fn emit_fragment(nodes: &[Node]) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    write_nodes(&mut writer, nodes);
    writer.finish()
}

fn write_nodes(writer: &mut Writer<Vec<u8>>, nodes: &[Node]) {
    walk(nodes, |visit| match visit {
        Visit::Enter(node) => match node {
            Node::Element { name, attrs, .. } => writer.start(name, attrs, is_empty_tag(node)),
            Node::Text { content, .. } => writer.text(content),
            Node::Cdata { content, .. } => writer.cdata(content),
            Node::Comment { content, .. } => writer.comment(content),
            Node::ProcessingInstruction { target, data, .. } => writer.pi(target, data),
            Node::Doctype { content, .. } => writer.doctype(content),
            Node::EntityRef { name, .. } => writer.entity(name),
            Node::Raw { content, .. } => writer.raw(content),
        },
        Visit::Leave(node) => writer.end(node.name().unwrap_or_default()),
    });
}
