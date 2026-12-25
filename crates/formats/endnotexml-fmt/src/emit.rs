//! The AST writer.

use std::io::Write;

use crate::ast::*;
use crate::node::{Visitor, walk};
use crate::structure::is_layout;
use crate::xml::Printer;

/// No whitespace is added, as in EndNote's own exports.
pub(crate) const INDENT: bool = false;

pub(crate) fn emit(doc: &EndNoteDoc) -> Vec<u8> {
    let mut printer = Printer::new(Vec::new(), INDENT);
    if let Some(decl) = &doc.xml_decl {
        printer.decl(
            &decl.version,
            decl.encoding.as_deref(),
            decl.standalone.as_deref(),
        );
    }
    walk(&doc.nodes, &mut printer);
    printer.finish().0
}

#[cfg(feature = "rescribe")]
pub(crate) fn emit_fragment(nodes: &[XmlNode]) -> String {
    let mut printer = Printer::new(Vec::new(), INDENT);
    walk(nodes, &mut printer);
    String::from_utf8_lossy(&printer.finish().0).into_owned()
}

impl<W: Write> Visitor for Printer<W> {
    fn start(&mut self, name: &str, attrs: &OwnedAttrs, self_closing: bool) {
        let attrs = attrs.iter().map(|(k, v)| (k.as_str(), v));
        let layout = is_layout(name, self.in_layout());
        Printer::start(self, name, attrs, self_closing, layout);
    }

    fn end(&mut self) {
        Printer::end(self);
    }

    fn leaf(&mut self, kind: LeafKind, content: &str) {
        Printer::leaf(self, kind, content);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_built_document() {
        let record = Element::new("record")
            .with_child(
                Element::new("ref-type")
                    .with_attr("name", "Book")
                    .with_text("6"),
            )
            .with_child(Element::new("notes").with_text(" a\r\nb & c"));
        let expected = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xml><records><record>\
                        <ref-type name=\"Book\">6</ref-type><notes> a&#13;\nb &amp; c</notes>\
                        </record></records></xml>";
        let xml = emit(&EndNoteDoc::new([record]));
        assert_eq!(String::from_utf8(xml).unwrap(), expected);
    }

    #[test]
    fn writes_only_what_the_declared_encoding_has() {
        let input =
            b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><xml><notes a=\"\xE9&#8217;\">\
                      it&#8217;s caf\xE9</notes></xml>";
        let (doc, diagnostics) = crate::parse::parse(input);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(emit(&doc), input);
    }

    #[test]
    fn unresolved_references_stay_references() {
        let input = "<xml><records><record x=\"&a;&amp;a;\"><notes>&b; &amp;b;</notes>x&c;y\
                     </record></records></xml>";
        let (doc, _) = crate::parse::parse(input.as_bytes());
        assert_eq!(String::from_utf8(emit(&doc)).unwrap(), input);
    }

    #[test]
    fn round_trips_everything() {
        let input = "<!DOCTYPE xml [<!ENTITY a \">\">]><xml a=\"&#10;b\">\n <records>\n  <!--c-->\n  \
                     <record>stray&#32;<year/><keywords></keywords><abstract> x&#13;<b> </b><![CDATA[&]]>\n\
                     </abstract></record></records></xml><?pi x?>";
        let (doc, _) = crate::parse::parse(input.as_bytes());
        let (again, _) = crate::parse::parse(&emit(&doc));
        assert_eq!(doc.strip_spans(), again.strip_spans());
    }
}
