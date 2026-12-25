//! The AST writer.

use crate::ast::*;
use crate::node::{Visitor, walk};
use crate::structure::Kind;
use crate::xml::Printer;

pub(crate) fn emit(doc: &OpmlDoc) -> Vec<u8> {
    let mut printer = Printer::new(Vec::new(), true);
    walk_doc(doc, &mut printer);
    printer.finish().0
}

/// Write nodes without any layout of their own.
#[cfg(feature = "rescribe")]
pub(crate) fn emit_fragment(nodes: &[XmlNode]) -> String {
    let mut printer = Printer::new(Vec::new(), false);
    walk(nodes, &mut printer);
    String::from_utf8_lossy(&printer.finish().0).into_owned()
}

/// Told about a document in document order.
pub(crate) trait DocVisitor: Visitor {
    fn decl(&mut self, decl: &XmlDecl);
    /// Start an element of any kind but [`Kind::Other`].
    fn start_typed(&mut self, kind: Kind, attrs: &OwnedAttrs, self_closing: bool);
}

pub(crate) fn walk_doc(doc: &OpmlDoc, visitor: &mut impl DocVisitor) {
    if let Some(decl) = &doc.xml_decl {
        visitor.decl(decl);
    }
    walk(&doc.prolog, visitor);
    if let Some(opml) = &doc.opml {
        let empty = opml.children.is_empty();
        visitor.start_typed(Kind::Opml, &opml.attrs, opml.self_closing && empty);
        for child in &opml.children {
            match child {
                OpmlItem::Head(head) => {
                    let empty = head.children.is_empty();
                    visitor.start_typed(Kind::Head, &head.attrs, head.self_closing && empty);
                    walk(&head.children, visitor);
                    visitor.end();
                }
                OpmlItem::Body(body) => {
                    let empty = body.children.is_empty();
                    visitor.start_typed(Kind::Body, &body.attrs, body.self_closing && empty);
                    walk_outlines(&body.children, visitor);
                    visitor.end();
                }
                OpmlItem::Node(node) => walk(std::slice::from_ref(node), visitor),
            }
        }
        visitor.end();
    }
    walk(&doc.epilog, visitor);
}

pub(crate) fn walk_outlines(items: &[OutlineItem], visitor: &mut impl DocVisitor) {
    let mut stack = vec![items.iter()];
    while let Some(siblings) = stack.last_mut() {
        match siblings.next() {
            Some(OutlineItem::Outline(o)) => {
                let empty = o.children.is_empty();
                visitor.start_typed(Kind::Outline, &o.attrs, o.self_closing && empty);
                stack.push(o.children.iter());
            }
            Some(OutlineItem::Node(node)) => walk(std::slice::from_ref(node), visitor),
            None => {
                stack.pop();
                if !stack.is_empty() {
                    visitor.end();
                }
            }
        }
    }
}

fn pairs(attrs: &OwnedAttrs) -> impl Iterator<Item = (&str, &AttrValue<'static>)> {
    attrs.iter().map(|(k, v)| (k.as_str(), v))
}

impl<W: std::io::Write> Visitor for Printer<W> {
    fn start(&mut self, name: &str, attrs: &OwnedAttrs, self_closing: bool) {
        Printer::start(self, name, pairs(attrs), self_closing, false);
    }

    fn end(&mut self) {
        Printer::end(self);
    }

    fn leaf(&mut self, kind: LeafKind, content: &str) {
        Printer::leaf(self, kind, content);
    }
}

impl<W: std::io::Write> DocVisitor for Printer<W> {
    fn decl(&mut self, decl: &XmlDecl) {
        let XmlDecl {
            version,
            encoding,
            standalone,
            ..
        } = decl;
        Printer::decl(self, version, encoding.as_deref(), standalone.as_deref());
    }

    fn start_typed(&mut self, kind: Kind, attrs: &OwnedAttrs, self_closing: bool) {
        Printer::start(self, kind.name(), pairs(attrs), self_closing, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_built_document() {
        let doc = OpmlDoc::new(
            Head::default().with_field("title", "A & B"),
            [Outline::new("P \"q\"\n").with_child(Outline::new("C"))],
        );
        let expected = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  \
                        <head>\n    <title>A &amp; B</title>\n  </head>\n  <body>\n    \
                        <outline text=\"P &quot;q&quot;&#10;\">\n      <outline text=\"C\"/>\n    \
                        </outline>\n  </body>\n</opml>";
        assert_eq!(String::from_utf8(emit(&doc)).unwrap(), expected);
    }

    #[test]
    fn round_trips_everything_around_the_outline() {
        let input = "<!DOCTYPE opml [<!ENTITY a \">\">]><?pi x?><opml version=\"1.0\" xmlns:a=\"b\">\
                     <!--1--><head a=\"b\"><title>x\n <i/>&#13;</title><title/></head>\
                     stray &#32;<body><outline text=\"&#10;\">&#32;t<x> </x></outline></body>\
                     <body/></opml><opml/>";
        let (doc, _) = crate::parse::parse(input.as_bytes());
        let (again, _) = crate::parse::parse(&emit(&doc));
        assert_eq!(doc.strip_spans(), again.strip_spans());
    }

    fn emit_as(label: &str, text: &str) -> Vec<u8> {
        let mut doc = OpmlDoc::new(Head::default(), [Outline::new(text)]);
        doc.xml_decl.as_mut().unwrap().encoding = Some(label.to_string());
        emit(&doc)
    }

    #[test]
    fn writes_only_what_the_declared_encoding_has() {
        for (label, text, expected) in [
            (
                "ISO-8859-1",
                "\u{E9}\u{2019}\u{2603}",
                b"\xE9&#8217;&#9731;".as_slice(),
            ),
            ("windows-1252", "\u{E9}\u{2019}\u{2603}", b"\xE9\x92&#9731;"),
            ("US-ASCII", "\u{E9}", b"&#233;"),
            ("ISO-8859-15", "\u{20AC}", b"\xA4"),
            ("no-such-label", "\u{E9}", "\u{E9}".as_bytes()),
        ] {
            let bytes = emit_as(label, text);
            assert!(
                bytes.windows(expected.len()).any(|w| w == expected),
                "{label}: {}",
                bytes.escape_ascii()
            );
        }
        let bytes = emit_as("no-such-label", "");
        assert!(bytes.starts_with(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    }

    #[test]
    fn writes_utf16() {
        for (label, start) in [
            ("UTF-16", b"\xFF\xFE<\0".as_slice()),
            ("UTF-16BE", b"\0<\0?"),
        ] {
            let bytes = emit_as(label, "\u{1F600}");
            assert!(bytes.starts_with(start), "{}", bytes.escape_ascii());
            let (doc, diagnostics) = crate::parse::parse(&bytes);
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            assert_eq!(doc.outlines().next().unwrap().text(), Some("\u{1F600}"));
            assert_eq!(emit(&doc), bytes);
        }
    }

    #[test]
    fn a_reference_in_layout_keeps_the_whitespace_around_it() {
        let input = "<opml version=\"2.0\"><body> a &x; b </body></opml>";
        let (doc, _) = crate::parse::parse(input.as_bytes());
        let (again, _) = crate::parse::parse(&emit(&doc));
        assert_eq!(doc.body().unwrap().children.len(), 3);
        assert_eq!(doc.strip_spans(), again.strip_spans());
    }

    #[test]
    fn output_is_linear_in_depth() {
        let input = format!("<opml><body>{}", "<outline>".repeat(100_000));
        let (doc, _) = crate::parse::parse(input.as_bytes());
        assert!(emit(&doc).len() < 20_000_000);
    }
}
