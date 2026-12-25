//! The AST reader: the tokenizer builds the tree directly.

use std::borrow::Cow;

use crate::ast::{Attribute, Diagnostic, DocBookDoc, Node, Span, XmlDecl};
use crate::scan::Scanner;
use crate::sink::Sink;
use crate::utf16::Utf16;

/// Parse a DocBook/XML document. Malformed input is recovered from and
/// reported, never dropped.
pub(crate) fn parse(input: &[u8]) -> (DocBookDoc, Vec<Diagnostic>) {
    match Utf16::detect(input) {
        Some((converter, mark)) => {
            let mut scanner = Scanner::for_utf16(converter);
            let mut text = Vec::new();
            scanner.receive(&input[mark..], &mut text);
            scanner.receive_end(&mut text);
            build(scanner, &text)
        }
        None => build(Scanner::new(), input),
    }
}

/// Parse a document that is already decoded. Its XML declaration may name the
/// encoding it was in, which doesn't matter here.
pub fn parse_str(input: &str) -> (DocBookDoc, Vec<Diagnostic>) {
    build(Scanner::for_decoded_input(), input.as_bytes())
}

/// Parse the text that an entity stands for.
pub(crate) fn parse_fragment(text: &str) -> Vec<Node> {
    build(Scanner::for_fragment(), text.as_bytes()).0.nodes
}

fn build(mut scanner: Scanner, input: &[u8]) -> (DocBookDoc, Vec<Diagnostic>) {
    let mut tree = TreeBuilder::default();
    while scanner.next(input, true, &mut tree) {}
    (tree.finish(), scanner.into_diagnostics())
}

#[derive(Default)]
pub(crate) struct TreeBuilder {
    doc: DocBookDoc,
    /// Open elements, outermost first.
    open: Vec<Node>,
}

impl Sink<'_> for TreeBuilder {
    fn decl(&mut self, decl: XmlDecl, _: Span) {
        self.doc.xml_decl = Some(decl);
    }

    fn doctype(&mut self, content: Cow<'_, str>, span: Span) {
        let content = content.into_owned();
        self.attach(Node::Doctype { content, span });
    }

    fn instruction(&mut self, target: Cow<'_, str>, data: Cow<'_, str>, span: Span) {
        self.attach(Node::ProcessingInstruction {
            target: target.into_owned(),
            data: data.into_owned(),
            span,
        });
    }

    fn start(&mut self, name: Cow<'_, str>, attrs: Vec<Attribute>, span: Span) {
        self.open.push(Node::Element {
            name: name.into_owned(),
            attrs,
            children: Vec::new(),
            self_closing: false,
            span,
        });
    }

    fn empty(&mut self, name: Cow<'_, str>, attrs: Vec<Attribute>, span: Span) {
        self.attach(Node::Element {
            name: name.into_owned(),
            attrs,
            children: Vec::new(),
            self_closing: true,
            span,
        });
    }

    fn end(&mut self, _: Cow<'_, str>, span: Span) {
        self.close(span.end);
    }

    fn text(&mut self, content: Cow<'_, str>, span: Span) {
        let content = content.into_owned();
        self.attach(Node::Text { content, span });
    }

    fn cdata(&mut self, content: Cow<'_, str>, span: Span) {
        let content = content.into_owned();
        self.attach(Node::Cdata { content, span });
    }

    fn comment(&mut self, content: Cow<'_, str>, span: Span) {
        let content = content.into_owned();
        self.attach(Node::Comment { content, span });
    }

    fn entity(&mut self, name: Cow<'_, str>, expansion: Option<Cow<'_, str>>, span: Span) {
        self.attach(Node::EntityRef {
            name: name.into_owned(),
            expansion: expansion.map(Cow::into_owned),
            span,
        });
    }
}

impl TreeBuilder {
    pub fn finish(mut self) -> DocBookDoc {
        while !self.open.is_empty() {
            self.close(0);
        }
        self.doc
    }

    fn close(&mut self, end: usize) {
        if let Some(mut node) = self.open.pop() {
            if let Node::Element { span, .. } = &mut node {
                span.end = span.end.max(end);
            }
            self.attach(node);
        }
    }

    pub fn attach(&mut self, node: Node) {
        match self.open.last_mut() {
            Some(Node::Element { children, .. }) => children.push(node),
            _ => self.doc.nodes.push(node),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{AttrStyle, Attribute};

    fn clean(input: &str) -> DocBookDoc {
        let (doc, diags) = parse(input.as_bytes());
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        doc
    }

    fn assert_round_trip(input: &str) -> DocBookDoc {
        let (doc, _) = parse(input.as_bytes());
        let emitted = crate::emit::emit(&doc);
        let (again, _) = parse(&emitted);
        assert_eq!(
            doc.strip_spans(),
            again.strip_spans(),
            "emitted: {}",
            String::from_utf8_lossy(&emitted)
        );
        doc
    }

    #[test]
    fn simple_article() {
        let doc = clean(
            "<?xml version=\"1.0\"?>\n<article xmlns=\"http://docbook.org/ns/docbook\">\n  \
             <title>Example</title>\n  <para>Hello, world!</para>\n</article>",
        );
        assert!(doc.xml_decl.is_some());
        let root = doc.root().unwrap();
        assert_eq!(root.name(), Some("article"));
        // Whitespace between elements is kept as text.
        assert_eq!(root.children().unwrap().len(), 5);
    }

    #[test]
    fn predefined_and_character_references_join_the_text() {
        let doc = clean("<para>a &amp; b &lt; &#65;&#x42;</para>");
        let children = doc.root().unwrap().children().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].text_content(), "a & b < AB");
    }

    #[test]
    fn entity_references_keep_their_name_and_expansion() {
        let doc = assert_round_trip(
            "<!DOCTYPE article [ <!ENTITY company \"Acme, Inc.\"> ]>\n\
             <para>By &company; &eacute; &nowhere;</para>",
        );
        let root = doc.root().unwrap();
        assert_eq!(root.text_content(), "By Acme, Inc. \u{e9} ");
        assert!(matches!(
            root.children().unwrap().last(),
            Some(Node::EntityRef { name, expansion: None, .. }) if name == "nowhere"
        ));
    }

    #[test]
    fn expansion_can_hold_markup() {
        let doc = clean(
            "<!DOCTYPE a [ <!-- don't --> <!ENTITY e '<emphasis>x</emphasis>y'> ]><a>&e;</a>",
        );
        let reference = &doc.root().unwrap().children().unwrap()[0];
        let nodes = reference.expansion_nodes().unwrap();
        assert_eq!(nodes[0].name(), Some("emphasis"));
        assert_eq!(doc.root().unwrap().text_content(), "xy");
    }

    #[test]
    fn attribute_spellings() {
        let doc = assert_round_trip(
            "<!DOCTYPE a [ <!ENTITY e 'v'> ]><a one='x\"y' two=\"&e;\n&amp;&#10;\" three=3 four>t</a>",
        );
        let attrs = doc.root().unwrap().attrs().unwrap();
        assert_eq!(attrs[0].value, "x\"y");
        assert_eq!(attrs[0].style, AttrStyle::Single);
        assert_eq!(attrs[1].value, "v &\n");
        assert_eq!(attrs[1].source.as_deref(), Some("&e;\n&amp;&#10;"));
        assert_eq!(attrs[2].style, AttrStyle::Unquoted);
        assert_eq!(
            attrs[3],
            Attribute {
                name: "four".into(),
                style: AttrStyle::Missing,
                ..Attribute::default()
            }
        );
    }

    #[test]
    fn malformed_input_is_kept_as_text() {
        for (input, text) in [
            ("<a>x & y &zz <b>q</b>; < 3</a>", "x & y &zz q; < 3"),
            ("<a>x</c>y</a>", "x</c>y"),
            ("<a>x<!-- y <b>z</b></a>", "x<!-- y z"),
            ("<a>x<b c=\"d <i>y</i></a>", "x<b c=\"d y"),
            ("<a>&#0;&#xD800;&;</a>", "&#0;&#xD800;&;"),
        ] {
            let doc = assert_round_trip(input);
            assert_eq!(doc.root().unwrap().text_content(), text);
            assert!(!parse(input.as_bytes()).1.is_empty());
        }
    }

    #[test]
    fn missing_end_tags() {
        let input = "<a><b><c>x</b>y";
        let (doc, diags) = parse(input.as_bytes());
        assert_eq!(diags.len(), 2);
        let root = doc.root().unwrap();
        assert_eq!(root.span(), Span::new(0, input.len()));
        let children = root.children().unwrap();
        assert_eq!(children.len(), 2);
        let c = &children[0].children().unwrap()[0];
        assert_eq!(c.span(), Span::new(6, 10));
    }

    #[test]
    fn line_breaks_and_carriage_returns() {
        let doc = assert_round_trip("<a>x\r\ny\rz&#13;</a>");
        assert_eq!(doc.root().unwrap().text_content(), "x\ny\nz\r");
    }

    #[test]
    fn latin1() {
        let input = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\xE9&#8212;</a>";
        let (doc, _) = parse(input);
        assert_eq!(doc.root().unwrap().text_content(), "\u{e9}\u{2014}");
        assert_eq!(
            crate::emit::emit(&doc),
            b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\xE9&#x2014;</a>"
        );
    }

    #[test]
    fn encodings() {
        let xml = |label: &str| format!("<?xml version=\"1.0\" encoding=\"{label}\"?><a>");
        let bytes = |label: &str, text: &[u8]| [xml(label).as_bytes(), text, b"</a>"].concat();
        for (input, text, clean) in [
            (bytes("windows-1252", b"\x93\xE9"), "\u{201c}\u{e9}", true),
            (bytes("ISO-8859-15", b"\xA4"), "\u{20ac}", true),
            (bytes("Shift_JIS", b"x"), "x", false),
            (bytes("UTF-8", b"\xE9"), "\u{fffd}", false),
            (bytes("US-ASCII", "\u{e9}".as_bytes()), "\u{e9}", false),
            (bytes("UTF-16", b"x"), "x", false),
            // A byte order mark says more than a label.
            (
                [
                    "\u{feff}".as_bytes(),
                    &bytes("ISO-8859-1", "\u{e9}".as_bytes()),
                ]
                .concat(),
                "\u{e9}",
                false,
            ),
            // The label counts even without the version, which is required.
            (
                b"<?xml encoding=\"ISO-8859-1\"?><a>\xE9</a>".to_vec(),
                "\u{e9}",
                false,
            ),
        ] {
            let (doc, diagnostics) = parse(&input);
            assert_eq!(doc.root().unwrap().text_content(), text, "{input:?}");
            assert_eq!(diagnostics.is_empty(), clean, "{input:?}: {diagnostics:?}");
            let (again, _) = parse(&crate::emit::emit(&doc));
            assert_eq!(again.root().unwrap().text_content(), text, "{input:?}");
        }
    }

    #[test]
    fn decoded_input_ignores_the_label() {
        let input = "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\u{e9}</a>";
        let (doc, diagnostics) = parse_str(input);
        assert_eq!(doc.root().unwrap().text_content(), "\u{e9}");
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn utf16() {
        let text = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><a>\u{e9}\u{4e2d}\u{1f600}</a>";
        for big_endian in [false, true] {
            let mut input = Vec::new();
            for unit in std::iter::once(0xFEFF).chain(text.encode_utf16()) {
                input.extend(if big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                });
            }
            let (doc, diagnostics) = parse(&input);
            assert_eq!(diagnostics, []);
            let root = doc.root().unwrap();
            assert_eq!(root.text_content(), "\u{e9}\u{4e2d}\u{1f600}");
            // After the mark and the declaration's 39 characters.
            assert_eq!(root.span(), Span::new(80, input.len()));
            let (again, diagnostics) = parse(&crate::emit::emit(&doc));
            assert_eq!(diagnostics, []);
            assert_eq!(again, doc);
        }
    }

    #[test]
    fn escaped_markup_in_an_entity_is_text() {
        for (value, text, elements) in [
            ("&lt;b>x&lt;/b>", "<b>x</b>", 0),
            ("&amp;lt;", "&lt;", 0),
            ("&#60;b/>x", "x", 1),
            ("&#38;#60;b/>", "<b/>", 0),
            ("<b c='&q;'>&q;</b>", "'", 1),
        ] {
            let doc = assert_round_trip(&format!(
                "<!DOCTYPE a [ <!ENTITY q \"&#39;\"> <!ENTITY e \"{value}\"> \
                 <!ENTITY outer \"&e;\"> ]><a>&outer;</a>"
            ));
            let root = doc.root().unwrap();
            assert_eq!(root.text_content(), text, "{value}");
            let nodes = root.children().unwrap()[0].expansion_nodes().unwrap();
            let count = nodes.iter().filter(|n| n.name().is_some()).count();
            assert_eq!(count, elements, "{value}");
        }
        let doc = clean("<!DOCTYPE a [ <!ENTITY e \"&amp;lt;\n&#10;\"> ]><a b='&e;'/>");
        // A line break in the declaration is a space, also from a character
        // reference: that is replaced when the declaration is read.
        assert_eq!(doc.root().unwrap().get_attr("b"), Some("&lt;  "));
    }

    #[test]
    fn unresolved_entities_are_diagnosed() {
        for declarations in [
            "",
            "<!ENTITY e SYSTEM \"e.xml\">",
            "<!ENTITY e \"&f;\"> <!ENTITY f \"&e;\">",
        ] {
            let input = format!("<!DOCTYPE a [ {declarations} ]><a b=\"&e;/x\">&e;</a>");
            let (doc, diagnostics) = parse(input.as_bytes());
            assert_eq!(diagnostics.len(), 2, "{input}: {diagnostics:?}");
            let attr = &doc.root().unwrap().attrs().unwrap()[0];
            assert_eq!(attr.value, "&e;/x");
            assert!(attr.unresolved);
            assert_eq!(crate::emit::emit(&doc), input.as_bytes());
        }
    }

    #[test]
    fn nested_empty_entities_are_not_expanded_each_time() {
        let mut input = String::from("<!DOCTYPE a [ <!ENTITY e0 \"\">");
        for i in 1..30 {
            let inner = format!("&e{};", i - 1).repeat(10);
            input += &format!("<!ENTITY e{i} \"{inner}\">");
        }
        input += "]><a>";
        input += &"&e29;".repeat(10_000);
        input += "</a>";
        let (doc, _) = parse(input.as_bytes());
        assert_eq!(doc.root().unwrap().children().unwrap().len(), 10_000);
    }

    #[test]
    fn violations_of_the_xml_grammar() {
        for input in [
            "<a>\u{1}</a>",
            "<a b=\"\u{fffe}\"/>",
            "<a>]]></a>",
            "<!-- a -- b --><a/>",
            "<a/>x",
            "<a/><b/>",
            "",
            "<!-- only -->",
            "<a/><!DOCTYPE a>",
            "<a><!DOCTYPE a></a>",
            "<!DOCTYPE a><!DOCTYPE a><a/>",
            "<!DOCTYPE a [ <!ATTLIST a b CDATA \"c\"> ]><a/>",
            "<?xml version=\"banana\"?><a/>",
            "<?xml version=\"1.0\" foo=\"bar\"?><a/>",
            "<?xml version=\"1.0\" standalone=\"maybe\"?><a/>",
            "<a><?xml version=\"1.0\"?></a>",
            "<\u{d7}/>",
            "<a \u{d7}=\"b\"/>",
        ] {
            let (_, diagnostics) = parse(input.as_bytes());
            assert_eq!(diagnostics.len(), 1, "{input:?}: {diagnostics:?}");
            assert_round_trip(input);
        }
    }

    #[test]
    fn a_second_byte_order_mark_is_text() {
        let doc = assert_round_trip("\u{feff}\u{feff}<a/>");
        assert_eq!(doc.nodes[0].text_content(), "\u{feff}");
    }

    #[test]
    fn nesting_does_not_use_the_stack() {
        let depth = 200_000;
        let input = "<a>".repeat(depth) + "x" + &"</a>".repeat(depth);
        let (doc, _) = parse(input.as_bytes());
        assert_eq!(crate::emit::emit(&doc), input.as_bytes());
        assert!(doc.clone() == doc);
        assert_eq!(doc.strip_spans().root().unwrap().text_content(), "x");
    }
}
