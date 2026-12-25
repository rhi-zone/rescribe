//! The AST reader. Tokens go straight into the tree, with one frame per open
//! element.

use crate::ast::*;
use crate::encoding::{Window, read_all};
use crate::structure::{Kind, Structure};
use crate::xml::{Attrs, Cursor, Token, warn_unclosed};

pub(crate) fn parse(input: &[u8]) -> (OpmlDoc, Vec<Diagnostic>) {
    let mut builder = Builder::default();
    read_all(input, |window| {
        builder.read(window);
    });
    builder.finish()
}

/// Parse text that has already been converted to UTF-8, so that the encoding
/// named in its XML declaration no longer applies.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_str(input: &str) -> (OpmlDoc, Vec<Diagnostic>) {
    let builder = Builder {
        cursor: Cursor::transcoded(),
        ..Builder::default()
    };
    run(builder, Window::whole(input.as_bytes()))
}

/// Parse a piece of XML that isn't a whole document.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_fragment(input: &str) -> Vec<XmlNode> {
    let builder = Builder {
        cursor: Cursor::fragment(),
        structure: Structure::fragment(),
        ..Builder::default()
    };
    run(builder, Window::whole(input.as_bytes())).0.prolog
}

#[cfg(feature = "rescribe")]
fn run(mut builder: Builder, window: Window<'_>) -> (OpmlDoc, Vec<Diagnostic>) {
    builder.read(window);
    builder.finish()
}

enum Frame {
    Opml(Opml),
    Head(Head),
    Body(Body),
    Outline(Outline),
    Other(Element),
}

#[derive(Default)]
pub(crate) struct Builder {
    cursor: Cursor,
    structure: Structure,
    frames: Vec<Frame>,
    doc: OpmlDoc,
    diagnostics: Vec<Diagnostic>,
}

impl Builder {
    /// Read all complete tokens in `window`. Returns how many bytes to drop
    /// from its front before the next call.
    pub(crate) fn read(&mut self, window: Window<'_>) -> usize {
        while let Some((token, span)) = self.cursor.next(
            window,
            self.structure.in_layout(),
            &self.structure.nesting,
            &mut self.diagnostics,
        ) {
            match token {
                Token::Decl {
                    version,
                    encoding,
                    standalone,
                } => {
                    self.doc.xml_decl = Some(XmlDecl {
                        version: version.into_owned(),
                        encoding: encoding.map(|e| e.into_owned()),
                        standalone: standalone.map(|s| s.into_owned()),
                        span,
                    });
                }
                Token::Start {
                    raw_name,
                    name,
                    attrs,
                    self_closing,
                } => {
                    let kind = self
                        .structure
                        .open(raw_name, &attrs, span, &mut self.diagnostics);
                    let attrs = owned(attrs);
                    self.frames.push(match kind {
                        Kind::Opml => Frame::Opml(Opml {
                            attrs,
                            children: Vec::new(),
                            self_closing,
                            span,
                        }),
                        Kind::Head => Frame::Head(Head {
                            attrs,
                            children: Vec::new(),
                            self_closing,
                            span,
                        }),
                        Kind::Body => Frame::Body(Body {
                            attrs,
                            children: Vec::new(),
                            self_closing,
                            span,
                        }),
                        Kind::Outline => Frame::Outline(Outline {
                            attrs,
                            children: Vec::new(),
                            self_closing,
                            span,
                        }),
                        Kind::Other => Frame::Other(Element {
                            name: name.into_owned(),
                            attrs,
                            children: Vec::new(),
                            self_closing,
                            span,
                        }),
                    });
                    if self_closing {
                        self.close(span.end);
                    }
                }
                Token::End { raw_name } => {
                    for _ in 1..self.structure.nesting.closed_by(raw_name) {
                        warn_unclosed(&mut self.diagnostics, span.start);
                        self.close(span.start);
                    }
                    self.close(span.end);
                }
                Token::Leaf(kind, content) => self.attach(XmlNode::Leaf(Leaf {
                    kind,
                    content: content.into_owned(),
                    span,
                })),
            }
        }
        self.cursor.advance_window()
    }

    pub(crate) fn finish(mut self) -> (OpmlDoc, Vec<Diagnostic>) {
        let end = self.cursor.pos();
        while !self.frames.is_empty() {
            warn_unclosed(&mut self.diagnostics, end);
            self.close(end);
        }
        self.structure.check_complete(end, &mut self.diagnostics);
        self.doc.span = Span::new(0, end);
        (self.doc, self.diagnostics)
    }

    /// Close the innermost open element.
    fn close(&mut self, end: usize) {
        self.structure.nesting.pop();
        match self.frames.pop() {
            Some(Frame::Opml(mut opml)) => {
                opml.span.end = end;
                self.doc.opml = Some(opml);
            }
            Some(Frame::Head(mut head)) => {
                head.span.end = end;
                self.attach_to_opml(OpmlItem::Head(head));
            }
            Some(Frame::Body(mut body)) => {
                body.span.end = end;
                self.attach_to_opml(OpmlItem::Body(body));
            }
            Some(Frame::Outline(mut outline)) => {
                outline.span.end = end;
                match self.frames.last_mut() {
                    Some(Frame::Outline(parent)) => &mut parent.children,
                    Some(Frame::Body(parent)) => &mut parent.children,
                    _ => unreachable!("Structure::open allows outlines nowhere else"),
                }
                .push(OutlineItem::Outline(outline));
            }
            Some(Frame::Other(mut element)) => {
                element.span.end = end;
                self.attach(XmlNode::Element(element));
            }
            None => {}
        }
    }

    fn attach_to_opml(&mut self, item: OpmlItem) {
        match self.frames.last_mut() {
            Some(Frame::Opml(opml)) => opml.children.push(item),
            _ => unreachable!("Structure::open allows head and body nowhere else"),
        }
    }

    fn attach(&mut self, node: XmlNode) {
        match self.frames.last_mut() {
            Some(Frame::Opml(opml)) => opml.children.push(OpmlItem::Node(node)),
            Some(Frame::Head(head)) => head.children.push(node),
            Some(Frame::Body(body)) => body.children.push(OutlineItem::Node(node)),
            Some(Frame::Outline(outline)) => outline.children.push(OutlineItem::Node(node)),
            Some(Frame::Other(element)) => element.children.push(node),
            None if self.doc.opml.is_some() => self.doc.epilog.push(node),
            None => self.doc.prolog.push(node),
        }
    }
}

fn owned(attrs: Attrs<'_>) -> OwnedAttrs {
    attrs
        .into_iter()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(input: &str) -> OpmlDoc {
        let (doc, diagnostics) = parse(input.as_bytes());
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        doc
    }

    #[test]
    fn reads_nested_outlines_and_head_fields() {
        let doc = clean(
            "<?xml version=\"1.0\"?>\n<opml version=\"2.0\">\n <head><title>A &amp; B</title>\n\
             <ownerEmail>a@example.com</ownerEmail></head>\n <body>\n  <outline text=\"P\">\n\
             <outline text=\"C\" isComment=\"true\"/></outline>\n </body>\n</opml>",
        );
        assert_eq!(doc.version(), Some("2.0"));
        let head = doc.head().unwrap();
        assert_eq!(head.title().as_deref(), Some("A & B"));
        assert_eq!(head.owner_email().as_deref(), Some("a@example.com"));
        let parent = doc.outlines().next().unwrap();
        assert_eq!(parent.children.len(), 1);
        let child = parent.outlines().next().unwrap();
        assert_eq!(child.is_comment(), Some(true));
        assert!(child.self_closing);
    }

    #[test]
    fn spans_cover_whole_elements() {
        let input =
            "<opml version=\"2.0\"><head/><body><outline text=\"A\"> x </outline></body></opml>";
        let doc = clean(input);
        let outline = doc.outlines().next().unwrap();
        assert_eq!(
            &input[outline.span.start..outline.span.end],
            "<outline text=\"A\"> x </outline>"
        );
        let OutlineItem::Node(XmlNode::Leaf(text)) = &outline.children[0] else {
            panic!("{outline:?}");
        };
        assert_eq!(&input[text.span.start..text.span.end], "x");
    }

    #[test]
    fn keeps_malformed_markup_as_text() {
        let input = "<opml version=\"2.0\"><head><title>A</%itle></head><body>\
                     <outline )ext=\"B\"/></x><outline text=\"C\"/></body></op";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert!(!diagnostics.is_empty());
        assert_eq!(doc.head().unwrap().title().as_deref(), Some("A</%itle>"));
        let body = doc.body().unwrap();
        let OutlineItem::Node(XmlNode::Leaf(text)) = &body.children[0] else {
            panic!("{body:?}");
        };
        assert_eq!(text.content, "<outline )ext=\"B\"/></x>");
        assert_eq!(doc.outlines().next().unwrap().text(), Some("C"));
    }

    #[test]
    fn decodes_the_declared_encoding() {
        let read = |label: &str, bytes: &[u8]| {
            let mut input = format!("<?xml version=\"1.0\" encoding=\"{label}\"?>").into_bytes();
            input.extend_from_slice(b"<opml version=\"1.0\"><head/><body><outline text=\"");
            input.extend_from_slice(bytes);
            input.extend_from_slice(b"\"/></body></opml>");
            let (doc, diagnostics) = parse(&input);
            let text = doc.outlines().next().unwrap().text().unwrap().to_string();
            (text, diagnostics.len(), doc.xml_decl.unwrap().encoding)
        };
        let label = |s: &str| Some(s.to_string());
        assert_eq!(
            read("ISO-8859-1", b"caf\xE9"),
            ("caf\u{E9}".into(), 0, label("ISO-8859-1"))
        );
        assert_eq!(
            read("ISO-8859-1", b"\x93"),
            ("\u{201C}".into(), 1, label("ISO-8859-1"))
        );
        assert_eq!(
            read("windows-1251", b"\xE9"),
            ("\u{439}".into(), 0, label("windows-1251"))
        );
        assert_eq!(
            read("UTF-7", b"\xC3\xA9"),
            ("\u{E9}".into(), 1, label("UTF-8"))
        );
        assert_eq!(
            read("UTF-16", b"\xC3\xA9"),
            ("\u{E9}".into(), 1, label("UTF-8"))
        );
    }

    #[test]
    fn a_byte_order_mark_decides_the_encoding() {
        let input = "\u{FEFF}<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\
                     <opml version=\"1.0\"><head/><body><outline text=\"\u{E9}\"/></body></opml>";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(doc.outlines().next().unwrap().text(), Some("\u{E9}"));
    }

    #[test]
    fn expands_declared_entities() {
        let doc = clean(
            "<!DOCTYPE opml [<?note don't?><!ENTITY c \"Ac&#109;e &lt;&d;\"><!ENTITY d '&amp; Co'>]>\
             <opml version=\"2.0\"><head><title>x&c;</title></head>\
             <body><outline text=\"&c;, Inc\"/></body></opml>",
        );
        assert_eq!(doc.head().unwrap().title().as_deref(), Some("xAcme <& Co"));
        let text = doc.outlines().next().unwrap().text();
        assert_eq!(text, Some("Acme <& Co, Inc"));
    }

    #[test]
    fn keeps_references_it_cannot_resolve() {
        let input = "<!DOCTYPE opml [<!ENTITY m '<b/>'><!ENTITY f SYSTEM 'f'><!ENTITY r '&r;'>\
                     <!ENTITY n '&nope;'>]>\
                     <opml version=\"2.0\"><head><title>a &nope; b</title></head>\
                     <body><outline text=\"&m; &amp;m; &f;&r;&n;\"/></body></opml>";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert_eq!(diagnostics.len(), 5, "{diagnostics:?}");
        let kinds: Vec<_> = doc.head().unwrap().children[0]
            .as_element()
            .unwrap()
            .children
            .iter()
            .map(|node| match node {
                XmlNode::Leaf(leaf) => (leaf.kind, leaf.content.as_str()),
                XmlNode::Element(_) => panic!("{node:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                (LeafKind::Text, "a "),
                (LeafKind::EntityRef, "nope"),
                (LeafKind::Text, " b")
            ]
        );
        let value = &doc.outlines().next().unwrap().attrs[0].1;
        assert_eq!(*value, "&m; &m; &f;&r;&n;");
        assert_eq!(value.references().collect::<Vec<_>>(), ["m", "f", "r", "n"]);
        let xml = String::from_utf8(crate::emit::emit(&doc)).unwrap();
        assert!(xml.contains("text=\"&m; &amp;m; &f;&r;&n;\""), "{xml}");
        assert!(xml.contains("<title>a &nope; b</title>"), "{xml}");
    }

    #[test]
    fn entities_cannot_multiply_the_input_without_limit() {
        let input = format!(
            "<!DOCTYPE opml [<!ENTITY a '{}'>]><opml version=\"2.0\"><head><title>{}</title>\
             </head><body/></opml>",
            "x".repeat(100_000),
            "&a;".repeat(100_000)
        );
        let (doc, _) = parse(input.as_bytes());
        assert!(doc.head().unwrap().title().unwrap().len() < 20 * input.len());
    }

    #[test]
    fn reports_what_xml_and_opml_forbid() {
        let count = |input: &str| parse(input.as_bytes()).1.len();
        let valid = "<opml version=\"2.0\"><head/><body/></opml>";
        assert_eq!(count(valid), 0);
        for bad in [
            "<opml version=\"2.0\"><head/><body>\u{1}</body></opml>",
            "<opml version=\"2.0\"><head/><body>]]></body></opml>",
            "<opml version=\"2.0\"><head/><body><!--a--b--></body></opml>",
            "<opml version=\"2.0\"><head/><body/><\u{D7}/></opml>",
            "<opml version=\"2.0\"><head/><body/></opml><b/>",
            "<opml version=\"2.0\"><head/><body/></opml>text",
            "<opml version=\"2.0\"><head/><body/></opml><!DOCTYPE opml>",
            "<opml version=\"2.0\"><head/><body/></opml><?xml version=\"1.0\"?>",
            "<?xml version=\"banana\"?><opml version=\"2.0\"><head/><body/></opml>",
            "<?xml version=\"1.0\" standalone=\"maybe\"?><opml version=\"2.0\"><head/><body/></opml>",
            "<?xml encoding=\"UTF-8\"?><opml version=\"2.0\"><head/><body/></opml>",
            "<opml><head/><body/></opml>",
            "<opml version=\"2.0\"><body/></opml>",
            "<opml version=\"2.0\"><head/></opml>",
            "<opml version=\"2.0\"><head><docs/><docs/></head><body/></opml>",
            "<opml version=\"2.0\"><head/><body><outline/></body></opml>",
        ] {
            assert_eq!(count(bad), 1, "{bad}");
        }
    }

    #[test]
    fn deep_nesting_does_not_recurse() {
        let input = format!(
            "<opml version=\"2.0\"><body>{}{}",
            "<outline text=\"x\">".repeat(200_000),
            "<b>".repeat(200_000)
        );
        let (doc, diagnostics) = parse(input.as_bytes());
        assert!(diagnostics.len() < 2000);
        let copy = doc.clone();
        assert_eq!(doc, copy);
        assert!(format!("{doc:?}").len() > 200_000);
        assert_eq!(doc.strip_spans(), copy.strip_spans());
        drop(copy);
        drop(doc);
    }
}
