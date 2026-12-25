//! The tree reader.

#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
use std::borrow::Cow;

#[cfg(feature = "reader-ast")]
use rescribe_format_api::Diagnostic;
use rescribe_format_api::Span;

use crate::ast::{Attribute, JatsDoc, Node, XmlDecl};
use crate::events::Attributes;
#[cfg(feature = "reader-ast")]
use crate::scan::Scanner;
#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
use crate::scan::Sink;

/// Parse a document. Malformed XML is diagnosed, and what it contains is kept.
#[cfg(feature = "reader-ast")]
pub(crate) fn parse(input: &[u8]) -> (JatsDoc, Vec<Diagnostic>) {
    let mut scanner = Scanner::new();
    match scanner.transcode(input) {
        Some(text) => build(&text, scanner),
        None => build(input, scanner),
    }
}

/// Parse a document that is already decoded: the encoding its XML declaration names is ignored.
#[cfg(feature = "reader-ast")]
pub fn parse_str(input: &str) -> (JatsDoc, Vec<Diagnostic>) {
    build(input.as_bytes(), Scanner::utf8())
}

#[cfg(feature = "reader-ast")]
fn build(input: &[u8], mut scanner: Scanner) -> (JatsDoc, Vec<Diagnostic>) {
    let mut builder = Builder::default();
    while scanner.step(input, true, &mut builder) {}
    (builder.finish(), scanner.diagnostics)
}

/// Assembles a tree from its parts in document order.
#[derive(Default)]
pub(crate) struct Builder {
    doc: JatsDoc,
    /// The elements not ended yet; their spans are empty.
    open: Vec<Node>,
}

impl Builder {
    pub(crate) fn declare(&mut self, declaration: XmlDecl) {
        self.doc.xml_decl = Some(declaration);
    }

    pub(crate) fn push(&mut self, node: Node) {
        match self.open.last_mut() {
            Some(Node::Element { children, .. }) => children.push(node),
            _ => self.doc.nodes.push(node),
        }
    }

    pub(crate) fn open(&mut self, name: String, attrs: Vec<Attribute<'static>>, start: usize) {
        self.open.push(Node::Element {
            name,
            attrs,
            children: Vec::new(),
            self_closing: false,
            span: Span::new(start, start),
        });
    }

    pub(crate) fn close(&mut self, end: usize) {
        if let Some(mut element) = self.open.pop() {
            if let Node::Element { span, .. } = &mut element {
                span.end = end;
            }
            self.push(element);
        }
    }

    pub(crate) fn finish(mut self) -> JatsDoc {
        while !self.open.is_empty() {
            self.close(0);
        }
        self.doc
    }
}

pub(crate) fn own_attrs(attrs: Attributes<'_>) -> Attributes<'static> {
    attrs.into_iter().map(Attribute::into_owned).collect()
}

#[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
impl<'a> Sink<'a> for Builder {
    fn declaration(
        &mut self,
        version: Cow<'a, str>,
        encoding: Option<Cow<'a, str>>,
        standalone: Option<Cow<'a, str>>,
        span: Span,
    ) {
        self.declare(XmlDecl {
            version: version.into_owned(),
            encoding: encoding.map(Cow::into_owned),
            standalone: standalone.map(Cow::into_owned),
            span,
        });
    }

    fn start(&mut self, name: Cow<'a, str>, attrs: Attributes<'a>, start: usize) {
        self.open(name.into_owned(), own_attrs(attrs), start);
    }

    fn empty(&mut self, name: Cow<'a, str>, attrs: Attributes<'a>, span: Span) {
        self.push(Node::Element {
            name: name.into_owned(),
            attrs: own_attrs(attrs),
            children: Vec::new(),
            self_closing: true,
            span,
        });
    }

    fn end(&mut self, _name: Cow<'a, str>, end: usize) {
        self.close(end);
    }

    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, span: Span) {
        self.push(Node::ProcessingInstruction {
            target: target.into_owned(),
            data: data.into_owned(),
            span,
        });
    }

    fn text(&mut self, text: Cow<'a, str>, span: Span) {
        let content = text.into_owned();
        self.push(Node::Text { content, span });
    }

    fn cdata(&mut self, text: Cow<'a, str>, span: Span) {
        let content = text.into_owned();
        self.push(Node::Cdata { content, span });
    }

    fn comment(&mut self, text: Cow<'a, str>, span: Span) {
        let content = text.into_owned();
        self.push(Node::Comment { content, span });
    }

    fn doctype(&mut self, content: Cow<'a, str>, span: Span) {
        let content = content.into_owned();
        self.push(Node::Doctype { content, span });
    }

    fn entity_ref(&mut self, name: Cow<'a, str>, span: Span) {
        let name = name.into_owned();
        self.push(Node::EntityRef { name, span });
    }

    fn raw(&mut self, xml: Cow<'a, str>, span: Span) {
        let content = xml.into_owned();
        self.push(Node::Raw { content, span });
    }
}

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::*;
    use crate::ast::{AttrPart, AttrValue};

    #[test]
    fn parses_simple_article() {
        let (doc, diags) = parse(
            br#"<?xml version="1.0"?>
<article article-type="research-article">
  <title>Example</title>
  <p>Hello, world!</p>
</article>"#,
        );
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(doc.xml_decl.is_some());
        let root = doc.root().unwrap();
        assert_eq!(root.name(), Some("article"));
        // The whitespace between the elements is text.
        let elements: Vec<_> = root
            .children()
            .unwrap()
            .iter()
            .filter(|n| matches!(n, Node::Element { .. }))
            .collect();
        assert_eq!(elements.len(), 2);
    }

    #[test]
    fn parses_attributes_and_entities() {
        let (doc, _) = parse(br#"<link url="a&amp;b">text</link>"#);
        let root = doc.root().unwrap();
        assert_eq!(root.get_attr("url").as_deref(), Some("a&b"));
        assert_eq!(root.text_content(), "text");
    }

    #[test]
    fn merges_text_around_predefined_entities() {
        let (doc, diags) = parse(b"<p>a &amp; b &lt; c</p>");
        assert!(diags.is_empty());
        let root = doc.root().unwrap();
        assert_eq!(root.children().unwrap().len(), 1);
        assert_eq!(root.text_content(), "a & b < c");
    }

    #[test]
    fn preserves_unresolvable_named_entity() {
        let (doc, diags) = parse(b"<p>a &custom; b</p>");
        assert_eq!(codes(&diags), ["jats::undeclared-entity"]);
        let root = doc.root().unwrap();
        let children = root.children().unwrap();
        assert_eq!(children.len(), 3);
        assert!(matches!(&children[1], Node::EntityRef { name, .. } if name == "custom"));
    }

    #[test]
    fn resolves_numeric_char_ref() {
        let (doc, _) = parse(b"<p>&#65;</p>");
        let root = doc.root().unwrap();
        assert_eq!(root.text_content(), "A");
    }

    #[test]
    fn resolves_entity_declared_in_internal_subset() {
        let (doc, diags) = parse(
            br#"<!DOCTYPE article [ <!ENTITY company "Acme, Inc."> ]>
<article><p>Made by &company;.</p></article>"#,
        );
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        let root = doc.root().unwrap();
        assert_eq!(root.text_content(), "Made by Acme, Inc..");
    }

    #[test]
    fn resolves_entity_via_standard_table_without_any_doctype() {
        let (doc, diags) = parse("<p>caf\u{e9} or caf&eacute;</p>".as_bytes());
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        let root = doc.root().unwrap();
        assert_eq!(root.text_content(), "caf\u{e9} or caf\u{e9}");
    }

    #[test]
    fn still_preserves_entity_unresolvable_by_either_layer() {
        let (doc, diags) = parse(
            br#"<!DOCTYPE article [ <!ENTITY company "Acme, Inc."> ]>
<article><p>a &undeclared; b</p></article>"#,
        );
        assert_eq!(codes(&diags), ["jats::undeclared-entity"]);
        let root = doc.root().unwrap();
        let p = root
            .children()
            .unwrap()
            .iter()
            .find_map(|n| match n {
                Node::Element { name, children, .. } if name == "p" => Some(children),
                _ => None,
            })
            .unwrap();
        assert!(
            p.iter()
                .any(|n| matches!(n, Node::EntityRef { name, .. } if name == "undeclared"))
        );
    }

    #[test]
    fn recovers_from_truncated_input() {
        let (doc, diags) = parse(b"<article><p>unterminated");
        assert!(!diags.is_empty());
        assert!(doc.root().is_some());
    }

    fn round_trip(input: &str) -> Vec<Diagnostic> {
        let (doc, diagnostics) = parse(input.as_bytes());
        let emitted = crate::emit::emit(&doc);
        let (again, _) = parse(&emitted);
        assert_eq!(
            doc.strip_spans(),
            again.strip_spans(),
            "{input:?} became {:?}",
            String::from_utf8_lossy(&emitted)
        );
        diagnostics
    }

    fn codes(diagnostics: &[Diagnostic]) -> Vec<&'static str> {
        diagnostics.iter().map(|d| d.code).collect()
    }

    #[test]
    fn well_formed_documents_round_trip() {
        for input in [
            "<?xml version='1.0' standalone='yes'?><a/>",
            "<!DOCTYPE a [ <!-- don't ]> --> <!ENTITY e \"]>'\"> <?p '?> ]><a>&e;</a>",
            "<a></a>",
            "<a b='&quot;&#10;&lt;' c=\"'\">&#13;&amp;amp;</a>",
            "<a><![CDATA[<b>&amp;]]><?p a  b ?><!-- c --></a>",
        ] {
            assert_eq!(codes(&round_trip(input)), [""; 0], "{input:?}");
        }
    }

    #[test]
    fn malformed_documents_keep_their_text_and_round_trip() {
        for (input, code) in [
            ("<a>x &foo <b>y</b></a>", "jats::malformed-reference"),
            ("<a>x < y</a>", "jats::malformed-markup"),
            ("<a>x <b c='y<d>z</d></a>", "jats::malformed-markup"),
            ("<a>x <!-- y</a>", "jats::malformed-markup"),
            ("<a>x</b>y</a>", "jats::stray-end-tag"),
            ("<a><b>x<c>y</b>z</a>", "jats::unclosed-element"),
            ("<a b c=d>x y z</a>", "jats::malformed-attribute"),
            (
                "<?xml version='1.0' e+coding='x'?><a>x y z</a>",
                "jats::malformed-declaration",
            ),
            (
                "<?xml version='1.0' encoding='UT`-8'?><a>x y z</a>",
                "jats::malformed-declaration",
            ),
            (
                "<?xml version='1.0' standalone='maybe'?><a>x y z</a>",
                "jats::malformed-declaration",
            ),
            ("<a b='x'c='y'>x y z</a>", "jats::malformed-attribute"),
            ("<a>x y z<b\u{D7}c></a>", "jats::malformed-markup"),
            ("<a>x y z<!-- a -- b --></a>", "jats::malformed-comment"),
            ("<a>x y z<!-- a ---></a>", "jats::malformed-comment"),
            ("<a>x y z]]></a>", "jats::cdata-end"),
            ("<a>x y z\u{1}</a>", "jats::invalid-character"),
            ("<a>x y z</a>&foo;", "jats::text-outside-root"),
            (
                "<!DOCTYPE a><!DOCTYPE b><a>x y z</a>",
                "jats::malformed-doctype",
            ),
            ("x y z", "jats::no-root"),
            (
                "<!DOCTYPE a [<!ENTITY e SYSTEM 'f'>]><a>x y z&e;</a>",
                "jats::external-entity",
            ),
        ] {
            let diagnostics = round_trip(input);
            assert!(
                codes(&diagnostics).contains(&code),
                "{input:?}: {diagnostics:?}"
            );
        }
    }

    #[test]
    fn unresolved_references_in_attributes_stay_references() {
        let input = "<a b=\"&amp;&base;/x&eacute;\"/>";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert_eq!(codes(&diagnostics), ["jats::undeclared-entity"]);
        assert_eq!(
            doc.root().unwrap().attrs().unwrap()[0].value,
            AttrValue::Mixed(vec![
                AttrPart::Text("&".into()),
                AttrPart::EntityRef("base".into()),
                AttrPart::Text("/x\u{e9}".into()),
            ])
        );
        assert_eq!(
            crate::emit::emit(&doc),
            "<a b=\"&amp;&base;/x\u{e9}\"/>".as_bytes()
        );
    }

    #[test]
    fn attribute_values_are_normalized_as_declared() {
        let input = "<!DOCTYPE a [<!-- <!ATTLIST a z CDATA '0'> --><!ENTITY e 'x\ny'>\
             <!ATTLIST a b CDATA \"1 > 0\" c (t|u) #IMPLIED d NMTOKENS #FIXED ' v  w '>]>\
             <a c=' t ' e='&e;&#10;'/>";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert_eq!(codes(&diagnostics), [""; 0]);
        let attribute = |name| doc.root().unwrap().get_attr(name).map(Cow::into_owned);
        assert_eq!(attribute("b").as_deref(), Some("1 > 0"));
        assert_eq!(attribute("c").as_deref(), Some("t"));
        assert_eq!(attribute("d").as_deref(), Some("v w"));
        assert_eq!(attribute("e").as_deref(), Some("x y\n"));
        assert_eq!(attribute("z"), None);
        assert!(crate::emit::emit(&doc).ends_with(b"<a c=\"t\" e=\"x y&#10;\"/>"));
        round_trip(input);
    }

    #[test]
    fn entities_are_text_only_if_all_they_refer_to_is() {
        let input = "<!DOCTYPE a [<!ENTITY b 'x &lt; y'><!ENTITY c '&b;&b;'>\
             <!ENTITY d '&nowhere;'>]><a>&c;&d;</a>";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert_eq!(codes(&diagnostics), ["jats::unexpanded-entity"]);
        assert!(diagnostics[0].message.contains("undeclared"));
        assert_eq!(doc.root().unwrap().text_content(), "x < yx < y");
    }

    #[test]
    fn utf16_is_decoded_and_spans_are_those_of_the_input() {
        let text = "<a>\u{e9}\u{1F600}<b/></a>";
        for (mark, to_bytes) in [
            (&b"\xFF\xFE"[..], u16::to_le_bytes as fn(u16) -> [u8; 2]),
            (&b"\xFE\xFF"[..], u16::to_be_bytes),
            (&b""[..], u16::to_le_bytes),
        ] {
            let mut input = mark.to_vec();
            input.extend(text.encode_utf16().flat_map(to_bytes));
            let (doc, diagnostics) = parse(&input);
            assert_eq!(codes(&diagnostics), [""; 0]);
            assert_eq!(crate::emit::emit(&doc), text.as_bytes());
            let Some(Node::Element { children, span, .. }) = doc.root() else {
                panic!("no root");
            };
            assert_eq!((span.start, span.end), (mark.len(), input.len()));
            let Node::Element { span, .. } = &children[1] else {
                panic!("no element");
            };
            let start = mark.len() + 2 * "<a>.xx".len();
            assert_eq!((span.start, span.end), (start, start + 2 * "<b/>".len()));
        }
    }

    #[test]
    fn the_number_of_diagnostics_is_bounded() {
        let (_, diagnostics) = parse("<a>& ".repeat(5000).as_bytes());
        assert_eq!(diagnostics.len(), 1001);
        assert_eq!(diagnostics[1000].code, "jats::too-many-problems");
    }

    #[test]
    fn entity_with_markup_stays_a_reference() {
        let (doc, _) = parse(b"<!DOCTYPE a [<!ENTITY e '<b/>'>]><a>&e;</a>");
        let children = doc.root().and_then(Node::children).unwrap();
        assert!(matches!(&children[0], Node::EntityRef { name, .. } if name == "e"));
    }

    #[test]
    fn entity_expansion_is_bounded() {
        let mut input = String::from("<!DOCTYPE a [<!ENTITY e0 'xxxxxxxxxx'>");
        for i in 1..30 {
            let reference = format!("&e{};", i - 1).repeat(10);
            input.push_str(&format!("<!ENTITY e{i} '{reference}'>"));
        }
        input.push_str("]><a>&e3;&e29;</a>");
        let (doc, _) = parse(input.as_bytes());
        let children = doc.root().and_then(Node::children).unwrap();
        assert!(matches!(&children[0], Node::Text { content, .. } if content.len() == 10_000));
        assert!(matches!(&children[1], Node::EntityRef { .. }));
    }

    #[test]
    fn latin1_is_decoded() {
        let (doc, _) = parse(b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE9</a>");
        assert_eq!(doc.root().unwrap().text_content(), "\u{e9}");
        assert!(crate::emit::emit(&doc).starts_with(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    }

    #[test]
    fn spans_cover_the_source() {
        let input = "<a>\u{e9}&amp;<b/>x</a>";
        let (doc, _) = parse(input.as_bytes());
        let Some(Node::Element { children, span, .. }) = doc.root() else {
            panic!("no root");
        };
        assert_eq!(&input[span.start..span.end], input);
        let Node::Text { span, .. } = &children[0] else {
            panic!("no text");
        };
        assert_eq!(&input[span.start..span.end], "\u{e9}&amp;");
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let input = "<a>".repeat(200_000);
        let (doc, _) = parse(input.as_bytes());
        let emitted = crate::emit::emit(&doc.strip_spans());
        assert_eq!(emitted.len(), input.len() + 200_000 * 4);
    }
}
