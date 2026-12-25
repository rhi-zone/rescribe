#![cfg(all(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-builder"
))]

use crate::events::{collect_doc, events_from_doc};
use crate::{
    AttrPart, BatchParser, Diagnostic, Emit, Event, Events, Node, OwnedEvent, Parse, Span,
    StreamingParser, TeiDoc, Writer, XmlDecl, parse_str,
};

/// Parse with every reader and write with both writers, and check that they agree, that the
/// output reads back as the same tree, and that every node has a span.
fn check(input: &[u8]) -> (TeiDoc, Vec<Diagnostic>, String) {
    let shown = String::from_utf8_lossy(input).into_owned();
    let (doc, diagnostics) = TeiDoc::parse(input);

    let mut iter = TeiDoc::events(input);
    let events: Vec<OwnedEvent> = iter.by_ref().map(Event::into_owned).collect();
    assert_eq!(iter.diagnostics(), diagnostics, "{shown}");
    assert_eq!(events, events_from_doc(&doc), "{shown}");
    assert_eq!(collect_doc(events.clone()), doc.strip_spans(), "{shown}");

    for size in [1, 2, 3, 7, input.len().max(1)] {
        let mut streamed = Vec::new();
        let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
        let mut batch = BatchParser::new();
        for chunk in input.chunks(size) {
            parser.feed(chunk);
            batch.feed(chunk);
        }
        assert_eq!(parser.finish(), diagnostics, "{shown} in chunks of {size}");
        assert_eq!(streamed, events, "{shown} in chunks of {size}");
        assert_eq!(batch.finish(), (doc.clone(), diagnostics.clone()));
    }

    let emitted = doc.emit();
    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event).unwrap();
    }
    assert_eq!(writer.finish(), emitted, "{shown}");
    let (again, _) = TeiDoc::parse(&emitted);
    assert_eq!(again.strip_spans(), doc.strip_spans(), "{shown}");

    let mut nodes: Vec<&Node> = doc.nodes.iter().collect();
    while let Some(node) = nodes.pop() {
        let Span { start, end } = node.span();
        assert!(start < end && end <= input.len(), "{shown}: {node:?}");
        nodes.extend(node.children().unwrap_or_default());
    }
    (
        doc,
        diagnostics,
        String::from_utf8_lossy(&emitted).into_owned(),
    )
}

fn codes(diagnostics: &[Diagnostic]) -> Vec<&'static str> {
    diagnostics.iter().map(|d| d.code).collect()
}

/// Check well-formed input that is written back unchanged.
fn verbatim(input: &str) -> TeiDoc {
    let (doc, diagnostics, emitted) = check(input.as_bytes());
    assert_eq!(diagnostics, [], "{input}");
    assert_eq!(emitted, input);
    doc
}

fn text(input: &str) -> String {
    let (doc, ..) = check(input.as_bytes());
    doc.nodes.iter().map(Node::text_content).collect()
}

#[test]
fn well_formed_documents_are_written_back_unchanged() {
    verbatim(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<!-- c -->\n\
         <?xml-model href=\"tei.rng\"?>\n<TEI xmlns=\"http://www.tei-c.org/ns/1.0\">\n  \
         <p xml:id=\"a\" n='1'>x<lb/>y<hi></hi><![CDATA[a < b & c]]></p>\n</TEI>\n"
            .replace('\'', "\"")
            .as_str(),
    );
    verbatim("<p>a &amp; b &lt; c &gt; d \"e\" 'f'</p>");
}

#[test]
fn doctypes_are_verbatim() {
    let doc = verbatim(
        "<!DOCTYPE TEI [ <!-- don't ]> --> <?p ]> ?> <!ENTITY company \"Acme ]> Inc.\"> ]>\
         <TEI>by &company;.</TEI>",
    );
    assert_eq!(doc.root().unwrap().text_content(), "by Acme ]> Inc..");
}

#[test]
fn entity_references_keep_their_name() {
    let input = "<p>caf&eacute; &undeclared;</p>";
    let (doc, diagnostics, emitted) = check(input.as_bytes());
    assert_eq!(emitted, input);
    assert_eq!(
        codes(&diagnostics),
        ["tei::undeclared-entity", "tei::undeclared-entity"]
    );
    let children = doc.root().unwrap().children().unwrap();
    assert_eq!(children.len(), 4);
    assert!(
        matches!(&children[1], Node::EntityRef { name, replacement: Some(text), .. }
        if name == "eacute" && &**text == "\u{e9}")
    );
    assert!(
        matches!(&children[3], Node::EntityRef { name, replacement: None, .. }
        if name == "undeclared")
    );
}

#[test]
fn an_entity_that_contains_markup_is_not_expanded() {
    let input = "<!DOCTYPE p [<!ENTITY e \"<hi>x</hi>\">]><p>&e;</p>";
    let (doc, diagnostics, emitted) = check(input.as_bytes());
    assert_eq!(emitted, input);
    assert_eq!(diagnostics[0].code, "tei::entity-with-markup");
    assert_eq!(doc.root().unwrap().text_content(), "");
}

#[test]
fn character_references() {
    assert_eq!(text("<p>&#65;&#x42;&#233;</p>"), "AB\u{e9}");
    assert_eq!(text("<p>&#0; &#xD800; &#x;</p>"), "&#0; &#xD800; &#x;");
    assert_eq!(text("<p>a&#13;b\r\nc\rd</p>"), "a\rb\nc\nd");
}

#[test]
fn attribute_values_are_normalized() {
    let (doc, _, emitted) = check(b"<p a='x\n&#10;y &quot;&eacute;&amp;' b=\"&nope; & z\"/>");
    let root = doc.root().unwrap();
    assert_eq!(root.get_attr("a"), Some("x \ny \"\u{e9}&"));
    assert_eq!(root.get_attr("b"), Some("&nope; & z"));
    assert_eq!(
        emitted,
        "<p a=\"x &#10;y &quot;&eacute;&amp;\" b=\"&nope; &amp; z\"/>"
    );
}

#[test]
fn entity_references_in_attributes_are_kept() {
    let doc = verbatim(
        "<!DOCTYPE p [<!ENTITY a \"1\n2\"><!ENTITY b \"\">]><p x=\"&a;&b;-&amp;c;\" y=\"&b;\"/>",
    );
    let root = doc.root().unwrap();
    assert_eq!(root.get_attr("x"), Some("1 2-&c;"));
    let parts: Vec<AttrPart<'_>> = root.attrs().unwrap()[0].1.parts().collect();
    let entity = |name, text| AttrPart::EntityRef {
        name,
        replacement: Some(text),
    };
    assert_eq!(
        parts,
        [entity("a", "1 2"), entity("b", ""), AttrPart::Text("-&c;")]
    );
}

#[test]
fn entity_values_with_references() {
    for (value, expected) in [
        ("a &lt; b", "a < b"),
        ("a &#38;#60; b", "a < b"),
        ("R&#38;#38;D", "R&D"),
        ("&z;&z;", "ZZ"),
        ("&y;&y;", "ZZZZ"),
    ] {
        let doc = verbatim(&format!(
            "<!DOCTYPE p [<!ENTITY e \"{value}\"><!ENTITY y \"&z;&z;\"><!ENTITY z \"Z\">]>\
             <p>&e;</p>"
        ));
        assert_eq!(doc.root().unwrap().text_content(), expected, "{value}");
    }
}

#[test]
fn entities_without_a_known_text_are_diagnosed() {
    for (declarations, code) in [
        ("<!ENTITY e \"&#60;hi/>\">", "tei::entity-with-markup"),
        (
            "<!ENTITY e \"&f;\"><!ENTITY f \"<hi/>\">",
            "tei::entity-with-markup",
        ),
        ("<!ENTITY e SYSTEM \"e.xml\">", "tei::external-entity"),
        ("<!ENTITY e \"&f;\">", "tei::unexpanded-entity"),
        ("<!ENTITY e \"&e;\">", "tei::recursive-entity"),
        ("", "tei::undeclared-entity"),
    ] {
        let input = format!("<!DOCTYPE p [{declarations}]><p a=\"&e;\">&e;</p>");
        let (doc, diagnostics, emitted) = check(input.as_bytes());
        assert_eq!(emitted, input);
        assert_eq!(codes(&diagnostics), [code, code], "{input}");
        assert_eq!(doc.root().unwrap().text_content(), "");
    }
    // The declaration can be in the external subset.
    verbatim("<!DOCTYPE p SYSTEM \"tei.dtd\"><p>&eacute;</p>");
}

#[test]
fn the_text_of_all_entities_is_limited() {
    let long = "x".repeat(1 << 20);
    let declarations: String = (0..20)
        .map(|i| format!("<!ENTITY e{i} \"{long}\">"))
        .collect();
    let references: String = (0..20).map(|i| format!("&e{i};")).collect();
    let input = format!("<!DOCTYPE p [{declarations}]><p>{references}</p>");
    let (doc, diagnostics) = TeiDoc::parse(input.as_bytes());
    assert_eq!(codes(&diagnostics), ["tei::unexpanded-entity"; 4]);
    assert_eq!(doc.emit(), input.as_bytes());

    let input = format!(
        "<!DOCTYPE p [<!ENTITY e \"{long}\">]><p>{}</p>",
        "&e;".repeat(100_000)
    );
    let (doc, diagnostics) = TeiDoc::parse(input.as_bytes());
    assert_eq!(diagnostics, []);
    let text = doc.root().unwrap().text_content();
    assert_eq!(text.len(), (16 << 20) + 3 * (100_000 - 16));
}

#[test]
fn malformed_markup_is_text() {
    for input in [
        "<p>a < b</p>",
        "<p>a <b c</p>",
        "<p>a <b c=\"d</p>",
        "<p>a <3>b</p>",
        "<p>a <b$c>d</p>",
        "<p>a </ b></p>",
        "<p>a <!b c></p>",
        "<p>AT&T &amp &;</p>",
        "<p>a <!-- b</p>",
        "<p>a <![CDATA[ b</p>",
        "<p>a <?b</p>",
        "<p>a</q>b</p>",
        "<p>a</p>b</p>",
        "<!DOCTYPE p [ <p>a</p>",
        "<p>a\u{1}b</p>",
        "<p>a\u{FFFE}b</p>",
        "<p>a]]>b</p>",
        "<?xml version=\"banana\"?><p/>",
        "<?xml version=\"1.0\" standalone=\"maybe\"?><p/>",
        "",
        "<!-- a -->",
        "text",
        "<",
        "&",
        "<p",
        "</p",
    ] {
        let (doc, diagnostics, _) = check(input.as_bytes());
        assert!(!diagnostics.is_empty(), "{input}");
        let kept: String = doc.nodes.iter().map(Node::text_content).collect();
        for word in input.split(|c: char| !c.is_alphanumeric()) {
            assert!(
                kept.contains(word) || format!("{doc:?}").contains(word),
                "{input} lost {word}: {kept}"
            );
        }
    }
}

#[test]
fn a_misplaced_or_ignored_construct_is_diagnosed() {
    for (input, code) in [
        ("<p/><![CDATA[a]]>", "tei::misplaced-text"),
        ("<p/>&amp;", "tei::misplaced-text"),
        ("<!DOCTYPE a><!DOCTYPE b><p/>", "tei::misplaced-doctype"),
        ("<p/><!DOCTYPE a>", "tei::misplaced-doctype"),
        (
            "<!DOCTYPE p [<!ATTLIST p rend CDATA \"italic\">]><p/>",
            "tei::attribute-declarations",
        ),
        ("", "tei::no-root"),
    ] {
        let (_, diagnostics, emitted) = check(input.as_bytes());
        assert_eq!(codes(&diagnostics), [code], "{input}");
        assert_eq!(emitted, input);
    }
}

#[test]
fn an_end_tag_closes_what_is_open_inside() {
    let (.., emitted) = check(b"<a><b>x</a>y");
    assert_eq!(emitted, "<a><b>x</b></a>y");
    let (.., emitted) = check(b"<a><b>x");
    assert_eq!(emitted, "<a><b>x</b></a>");
}

#[test]
fn malformed_declarations_are_kept() {
    for input in [
        "<?xml version=\"1.0\" enco\"ing=\"UTF-8\"?><p/>",
        "\n<?xml version=\"1.0\"?><p/>",
        "<?xml?><p/>",
    ] {
        let (doc, diagnostics, emitted) = check(input.as_bytes());
        assert_eq!(doc.xml_decl, None);
        assert!(!diagnostics.is_empty());
        assert_eq!(emitted, input);
    }
}

#[test]
fn diagnostics_are_limited() {
    let (_, diagnostics) = TeiDoc::parse("<p>AT&T</p>".repeat(5000).as_bytes());
    assert_eq!(diagnostics.len(), 1001);
    assert_eq!(diagnostics[1000].code, "tei::too-many-diagnostics");
}

#[test]
fn a_problem_is_diagnosed_once() {
    for input in [
        &b"<!DOCTYPE p [<!-- \xFF -->]><p/>"[..],
        b"<p>&\xFF</p>",
        b"<p><a\xFF$></p>",
    ] {
        let (_, diagnostics, _) = check(input);
        let invalid = codes(&diagnostics)
            .iter()
            .filter(|&&code| code == "tei::invalid-encoding")
            .count();
        assert_eq!(invalid, 1, "{diagnostics:?}");
    }
}

#[test]
fn single_byte_encodings() {
    for (label, bytes, expected) in [
        ("ISO-8859-1", &b"\xE9<!--\xE8-->"[..], "\u{e9}"),
        ("ISO-8859-1", b"\x93", "\u{93}"),
        ("windows-1252", b"\x93<\xE9/>", "\u{201c}"),
        ("ISO-8859-15", b"\xA4", "\u{20ac}"),
        ("KOI8-R", b"\xC1", "\u{430}"),
        ("US-ASCII", b"&#233;", "\u{e9}"),
    ] {
        let mut input = format!("<?xml version=\"1.0\" encoding=\"{label}\"?><p a=\"").into_bytes();
        if !bytes.contains(&b'<') {
            input.extend(bytes);
        }
        input.extend(b"\">");
        input.extend(bytes);
        input.extend(b"</p>");
        let (doc, diagnostics, _) = check(&input);
        assert_eq!(diagnostics, [], "{label}");
        assert_eq!(doc.root().unwrap().text_content(), expected);
        assert_eq!(doc.emit(), input, "{label}");
    }
}

/// `text` in UTF-16 with a byte order mark.
fn utf16(text: &str, to_bytes: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let units = std::iter::once(0xFEFF).chain(text.encode_utf16());
    units.flat_map(to_bytes).collect()
}

#[test]
fn utf16_is_read_and_written() {
    let text =
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<p a=\"\u{e9}\">\u{20ac}\u{1d11e}<b/></p>";
    for to_bytes in [u16::to_le_bytes, u16::to_be_bytes] {
        let input = utf16(text, to_bytes);
        let (doc, diagnostics, _) = check(&input);
        assert_eq!(diagnostics, []);
        assert_eq!(doc.emit(), utf16(text, u16::to_le_bytes));
        let root = doc.root().unwrap();
        assert_eq!(root.get_attr("a"), Some("\u{e9}"));
        assert_eq!(root.text_content(), "\u{20ac}\u{1d11e}");
        // The spans are into the UTF-16.
        let Span { start, end } = root.children().unwrap()[1].span();
        let element: Vec<u8> = "<b/>".encode_utf16().flat_map(to_bytes).collect();
        assert_eq!(input[start..end], element);
    }

    // Without a byte order mark.
    let text = "<?xml version=\"1.0\" encoding=\"UTF-16BE\"?><p>\u{e9}</p>";
    let input: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let (doc, diagnostics, _) = check(&input);
    assert_eq!(diagnostics, []);
    assert_eq!(doc.emit(), input);

    // An unpaired surrogate, and half a code unit at the end.
    let mut input = utf16("<p>a", u16::to_le_bytes);
    input.extend([0, 0xD8, b'b', 0, b'c']);
    let (doc, diagnostics, _) = check(&input);
    assert_eq!(doc.root().unwrap().text_content(), "a\u{FFFD}b\u{FFFD}");
    assert_eq!(
        codes(&diagnostics),
        ["tei::invalid-encoding", "tei::unclosed-element"]
    );
}

#[test]
fn the_declared_encoding_is_the_one_written() {
    let text = |label: &str| format!("<?xml version=\"1.0\" encoding=\"{label}\"?><p>\u{e9}</p>");
    // Decoded by the caller, so the label says how to write it.
    let (doc, diagnostics) = parse_str(&text("windows-1252"));
    assert_eq!(diagnostics, []);
    assert!(doc.emit().ends_with(b"<p>\xE9</p>"));

    // Only UTF-8 can be written for these.
    for label in ["Shift_JIS", "nonsense"] {
        let (doc, diagnostics) = TeiDoc::parse(text(label).as_bytes());
        assert_eq!(codes(&diagnostics), ["tei::unsupported-encoding"]);
        assert_eq!(doc.emit(), text("UTF-8").as_bytes());
    }

    // The label is wrong.
    for label in ["UTF-16", "ISO-8859-1"] {
        let input = [b"\xEF\xBB\xBF", text(label).as_bytes()].concat();
        let (doc, diagnostics, _) = check(&input);
        assert_eq!(doc.root().unwrap().text_content(), "\u{e9}");
        assert_eq!(codes(&diagnostics), ["tei::unsupported-encoding"]);
    }

    // There are no references in comments and names.
    for content in ["<!--\u{20ac}-->", "<![CDATA[\u{20ac}]]>", "<\u{20ac}/>"] {
        let input = text("ISO-8859-1").replace('\u{e9}', content);
        let (doc, _) = parse_str(&input);
        let expected = input.replace("ISO-8859-1", "UTF-8");
        assert_eq!(String::from_utf8(doc.emit()).unwrap(), expected);
        let mut writer = Writer::new(Vec::new());
        let result = events_from_doc(&doc)
            .into_iter()
            .try_for_each(|event| writer.write_event(event));
        assert!(result.is_err());
    }

    let (doc, diagnostics, _) = check(b"\xEF\xBB\xBF<p>a\xFFb</p>");
    assert_eq!(doc.root().unwrap().text_content(), "a\u{fffd}b");
    assert_eq!(diagnostics.len(), 1);
}

#[test]
fn the_writer_refuses_what_would_not_read_back() {
    let element = |name: &'static str| Event::StartElement {
        name: name.into(),
        attrs: vec![],
    };
    let attribute = |name: &'static str| Event::EmptyElement {
        name: "a".into(),
        attrs: vec![(name.into(), "x".into())],
    };
    let write = |mut writer: Writer<Vec<u8>>, event| writer.write_event(event);
    for event in [
        element("a b"),
        element(""),
        attribute("x=\"\" y"),
        Event::Comment("a-->b".into()),
        Event::EntityRef {
            name: "a;b".into(),
            replacement: None,
        },
        Event::ProcessingInstruction {
            target: "t".into(),
            data: "a?>b".into(),
        },
    ] {
        assert!(
            write(Writer::new(vec![]), event.clone()).is_err(),
            "{event:?}"
        );
        assert!(write(Writer::strict(vec![]), event).is_err());
    }
    for event in [
        Event::Comment("a--b".into()),
        Event::Comment("a-".into()),
        Event::Text("\u{1}".into()),
        Event::Cdata("\u{FFFE}".into()),
        Event::EmptyElement {
            name: "a".into(),
            attrs: vec![("x".into(), "1".into()), ("x".into(), "2".into())],
        },
    ] {
        assert!(
            write(Writer::new(vec![]), event.clone()).is_ok(),
            "{event:?}"
        );
        assert!(write(Writer::strict(vec![]), event).is_err());
    }

    let doc = TeiDoc {
        xml_decl: None,
        nodes: vec![Node::Element {
            name: "1 b".to_string(),
            attrs: vec![],
            children: vec![],
            self_closing: true,
            span: Span::NONE,
        }],
    };
    assert_eq!(doc.emit(), b"<_1_b/>");
}

#[test]
fn constructed_content_cannot_break_out() {
    let span = Span::NONE;
    let doc = TeiDoc {
        xml_decl: Some(XmlDecl {
            version: "1.0".to_string(),
            ..XmlDecl::default()
        }),
        nodes: vec![Node::Element {
            name: "p".to_string(),
            attrs: vec![("a".to_string(), "\"\r\n\t<&".into())],
            children: vec![
                Node::Comment {
                    content: "a-->b".to_string(),
                    span,
                },
                Node::Cdata {
                    content: "a]]>b".to_string(),
                    span,
                },
                Node::ProcessingInstruction {
                    target: "t".to_string(),
                    data: "a?>b".to_string(),
                    span,
                },
            ],
            self_closing: false,
            span,
        }],
    };
    let (again, diagnostics) = TeiDoc::parse(&doc.emit());
    let root = again.root().unwrap();
    assert_eq!(root.get_attr("a"), Some("\"\r\n\t<&"));
    assert_eq!(root.text_content(), "a]]>b");
    assert_eq!(again.nodes.len(), 1);
    assert!(
        diagnostics
            .iter()
            .all(|d| d.code == "tei::malformed-comment")
    );
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let depth = 200_000;
    let input = "<a>".repeat(depth) + "x" + &"</a>".repeat(depth);
    let (doc, diagnostics) = TeiDoc::parse(input.as_bytes());
    assert!(diagnostics.is_empty());
    assert_eq!(doc.emit(), input.as_bytes());
    assert!(doc.clone() == doc);
    assert_eq!(doc.root().unwrap().text_content(), "x");
    assert_eq!(TeiDoc::events(input.as_bytes()).count(), 2 * depth + 1);
    assert_eq!(doc.strip_spans().root().unwrap().span(), Span::NONE);
}
