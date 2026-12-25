use rescribe_core::{Document, Node, Resource, ResourceId, WarningKind};
use rescribe_std::{node, prop};

use super::{emit, parse, parse_bytes};
use crate::{FictionBook, Parse, fragment_to_xml};

const START: &str = r#"<FictionBook xmlns:x="urn:x"><!--c--><description><title-info><genre match="90">prose</genre><author><nickname>N</nickname></author><book-title>T</book-title><lang>en</lang></title-info></description>"#;

fn written(doc: &Document) -> String {
    let (book, _) = FictionBook::parse(&emit(doc).unwrap().value);
    fragment_to_xml(&book.root.children)
}

fn text(s: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, s)
}

fn p(s: &str) -> Node {
    Node::new(node::PARAGRAPH).child(text(s))
}

fn document(nodes: impl IntoIterator<Item = Node>) -> Document {
    Document::new().with_content(Node::new(node::DOCUMENT).children(nodes))
}

/// FB2 content comes back unchanged through the IR.
#[test]
fn content_round_trips() {
    for body in [
        // Notes bodies keep their place and number, even when empty.
        r#"<body><section/></body><body name="notes"><section id="n"><p>1</p></section></body><body name="comments"><section/></body>"#,
        r#"<body/><body name="notes"><section id="a"/></body><body name="notes"><section id="b"/></body>"#,
        r#"<body/><body name="notes"/>"#,
        r#"<body name="notes"><section id="n"/></body>"#,
        "",
        // Nothing moves out of its place between bodies.
        "<body/><!--a--><body><section/></body><p>b</p>c<!--d-->",
        "<body><title><empty-line/></title><section><title><empty-line/><p>A</p></title></section></body>",
        r##"<body><section><image l:href="#missing"/><image l:href="#b"/><p><image l:href="a/b.png"/><image y:href="#b" xmlns:y="u"/></p></section></body>"##,
        r#"<body><title><p>A</p><empty-line/><p>B</p></title><epigraph id="e"><p>x</p><text-author>y</text-author></epigraph><section id="s"><title><p>C</p></title><p>z</p></section></body>"#,
        r#"<body xml:lang="ru"><section><image l:href="i.png" alt="a" title="t"/><annotation><p>x</p><subtitle>y</subtitle></annotation><p id="p">z</p><empty-line/><p/></section></body>"#,
        r##"<body><section><p>a <style name="n">b</style> <a l:href="#n" type="note">1</a> <a l:href="u" l:type="simple">c</a> <code>d <strong>e</strong></code></p></section></body><body name="notes"><section id="n"><title><p>1</p></title><p>note</p></section></body>"##,
        r#"<body><section><p>x</p></section></body><body name="notes"><title><p>Notes</p></title><section id="n"><p>note</p></section></body>"#,
        r#"<body><section><poem id="q"><title><p>T</p></title><epigraph><p>e</p></epigraph><subtitle>s</subtitle><stanza xml:lang="en"><title><p>t</p></title><subtitle>u</subtitle><v>one</v><v>two</v></stanza><text-author>w</text-author><date value="1999-01-01">1999</date></poem></section></body>"#,
        r#"<body><section><table id="t" style="s"><tr align="center"><th colspan="2" align="right">a</th></tr><tr><td rowspan="1" valign="top">b</td><td>c</td></tr></table></section></body>"#,
        r#"<body><section><cite id="c"><p>a</p><cite><p>nested</p></cite><subtitle>s</subtitle><text-author>w</text-author></cite><p>x<p>y</p><!--c-->z</p></section></body>"#,
    ] {
        let source = format!(
            "{START}{body}<binary id=\"b\" content-type=\"image/png\">aGk=</binary></FictionBook>"
        );
        let doc = parse(&source).unwrap().value;
        let (original, _) = FictionBook::parse(source.as_bytes());
        assert_eq!(written(&doc), fragment_to_xml(&original.root.children));
    }
}

#[test]
fn changed_metadata_wins() {
    let mut doc = parse(&format!("{START}<body/></FictionBook>"))
        .unwrap()
        .value;
    doc.metadata.set("title", "New");
    doc.metadata.remove("author");
    let xml = written(&doc);
    assert!(xml.contains("<book-title>New</book-title>"), "{xml}");
    assert!(xml.contains(r#"<genre match="90">prose</genre>"#), "{xml}");
    assert!(!xml.contains("<author>"), "{xml}");
}

#[test]
fn headings_become_nested_sections() {
    let heading = |level: i64, s: &str| {
        Node::new(node::HEADING)
            .prop(prop::LEVEL, level)
            .child(text(s))
    };
    let doc = document([
        heading(1, "A"),
        p("a"),
        heading(2, "B"),
        p("b"),
        heading(1, "C"),
    ]);
    let xml = written(&doc);
    assert!(
        xml.ends_with(
            "<body><section><title><p>A</p></title><section><p>a</p></section>\
             <section><title><p>B</p></title><p>b</p></section></section>\
             <section><title><p>C</p></title></section></body>"
        ),
        "{xml}"
    );
}

#[test]
fn unsupported_nodes_are_reported() {
    let doc =
        Document::new().with_content(Node::new(node::DOCUMENT).child(Node::new(node::LIST).child(
            Node::new(node::LIST_ITEM).child(Node::new(node::TEXT).prop(prop::CONTENT, "one")),
        )));
    let result = emit(&doc).unwrap();
    assert!(!result.warnings.is_empty());
    assert!(written(&doc).contains("<p>\u{2022} one</p>"));
}

fn warned(doc: &Document, key: &str) -> bool {
    emit(doc).unwrap().warnings.iter().any(|w| match &w.kind {
        WarningKind::UnsupportedProperty(k) | WarningKind::UnsupportedNode(k) => k == key,
        _ => false,
    })
}

#[test]
fn fb2_without_description_or_body_gets_none() {
    let doc = parse("<FictionBook/>").unwrap().value;
    let result = emit(&doc).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert_eq!(written(&doc), "");
}

#[test]
fn added_notes_join_the_notes_body() {
    let source = r#"<FictionBook><body/><body name="notes"><title><p>N</p></title><section id="a"/></body></FictionBook>"#;
    let mut doc = parse(source).unwrap().value;
    doc.content.children.push(
        Node::new(node::FOOTNOTE_DEF)
            .prop(prop::LABEL, "b")
            .child(p("x")),
    );
    assert_eq!(
        written(&doc),
        r#"<body/><body name="notes"><title><p>N</p></title><section id="a"/><section id="b"><p>x</p></section></body>"#
    );
}

#[test]
fn images_refer_to_resources() {
    let image = |url: &str| Node::new(node::IMAGE).prop(prop::URL, url);
    let mut doc = document([Node::new(node::PARAGRAPH).children([
        image("i"),
        image("pics/a.png"),
        image("data:image/png;base64,aGk="),
        image("gone.png"),
    ])]);
    doc.resources.insert(
        ResourceId::from_string("i"),
        Resource::new("image/png", b"hi".to_vec()).with_name("pics/a.png"),
    );
    let xml = written(&doc);
    for href in ["#i", "data:image/png;base64,aGk=", "gone.png"] {
        assert!(
            xml.contains(&format!("<image l:href=\"{href}\"/>")),
            "{xml}"
        );
    }
    assert_eq!(xml.matches("\"#i\"").count(), 2, "{xml}");
    assert_eq!(
        emit(&doc)
            .unwrap()
            .warnings
            .iter()
            .filter(|w| w.message.starts_with("image:"))
            .count(),
        2
    );
}

#[test]
fn blocks_in_a_cell_stay_apart() {
    let doc = document([Node::new(node::TABLE).child(
        Node::new(node::TABLE_ROW).child(Node::new(node::TABLE_CELL).children([p("a"), p("b")])),
    )]);
    assert!(written(&doc).contains("<td>a b</td>"));
    assert!(warned(&doc, node::PARAGRAPH));
}

#[test]
fn losses_are_reported() {
    let link = Node::new(node::LINK)
        .prop(prop::URL, "u")
        .prop(prop::TITLE, "t")
        .child(text("x"));
    let code = Node::new(node::CODE_BLOCK)
        .prop(prop::LANGUAGE, "rust")
        .prop(prop::CONTENT, "a\nb");
    let styled = Node::new(node::SPAN)
        .prop(prop::STYLE_COLOR, "red")
        .child(text("y"));
    let mut doc = document([
        Node::new(node::PARAGRAPH).children([link, Node::new(node::LINE_BREAK), styled]),
        code,
    ]);
    doc.metadata.set("rights", "r");
    for key in [
        prop::TITLE,
        prop::LANGUAGE,
        prop::STYLE_COLOR,
        node::LINE_BREAK,
        node::CODE_BLOCK,
        "rights",
    ] {
        assert!(warned(&doc, key), "{key}");
    }
}

#[test]
fn metadata_is_written_in_schema_order() {
    let mut doc = document([p("x")]);
    for (key, value) in [
        ("lang", "fr"),
        ("author", "A B"),
        ("title", "T"),
        ("date", "1999"),
        ("publisher", "P"),
    ] {
        doc.metadata.set(key, value);
    }
    assert_eq!(
        written(&doc),
        "<description><title-info><genre>prose</genre>\
         <author><first-name>A</first-name><last-name>B</last-name></author>\
         <book-title>T</book-title><date>1999</date><lang>fr</lang></title-info>\
         <document-info><program-used>rescribe</program-used></document-info>\
         <publish-info><publisher>P</publisher></publish-info></description>\
         <body><section><p>x</p></section></body>"
    );

    let mut doc = parse(&format!("{START}<body/></FictionBook>"))
        .unwrap()
        .value;
    doc.metadata.set("keywords", "k");
    let xml = written(&doc);
    assert!(
        xml.contains("<keywords>k</keywords><lang>en</lang>"),
        "{xml}"
    );
}

#[test]
fn encoded_input_is_read_as_bytes() {
    let mut input = b"<?xml version='1.0' encoding='windows-1251'?><FictionBook><body>".to_vec();
    input.extend(b"<title><p>\xE0</p></title></body></FictionBook>");
    let doc = parse_bytes(&input).unwrap().value;
    let title = &doc.content.children[0].children[0].children[0];
    assert_eq!(title.props.get_str(prop::CONTENT), Some("\u{430}"));
}

#[test]
fn deep_nesting_is_kept_as_xml() {
    let depth = 10_000;
    let source = format!(
        "<FictionBook><body>{}{}</body></FictionBook>",
        "<section>".repeat(depth),
        "</section>".repeat(depth)
    );
    let result = parse(&source).unwrap();
    assert!(!result.warnings.is_empty());
    assert_eq!(
        written(&result.value),
        format!(
            "<body>{}<section/>{}</body>",
            "<section>".repeat(depth - 1),
            "</section>".repeat(depth - 1)
        )
    );
}

/// Every element of the description, nested in itself.
#[test]
fn deep_description_does_not_recurse() {
    let depth = 50_000;
    for tag in [
        "sequence",
        "annotation",
        "author",
        "coverpage",
        "keywords",
        "date",
    ] {
        for section in ["title-info", "publish-info", "document-info", "custom-info"] {
            let source = format!(
                "<FictionBook><description><{section}>{}",
                format!("<{tag}>").repeat(depth)
            );
            let doc = parse(&source).unwrap().value;
            assert!(emit(&doc).unwrap().value.len() > source.len());
        }
    }
}

#[test]
fn nested_series_are_listed() {
    let source = r#"<FictionBook><description><title-info><sequence name="A" number="1"><sequence name="B"/></sequence></title-info></description></FictionBook>"#;
    let doc = parse(source).unwrap().value;
    assert_eq!(
        doc.metadata.get_str("fb2:title-info:sequence"),
        Some("A 1, B")
    );
}

#[test]
fn missing_metadata_is_reported() {
    let warnings = emit(&document([p("x")])).unwrap().warnings;
    let message = warnings
        .iter()
        .map(|w| w.message.as_str())
        .find(|m| m.contains("requires metadata"))
        .unwrap();
    for name in ["genre", "author", "book-title", "lang (written as \"en\")"] {
        assert!(message.contains(name), "{message}");
    }
}

#[test]
fn ids_and_names_without_a_place_are_reported() {
    let cell = |content: Node| {
        document([Node::new(node::TABLE)
            .child(Node::new(node::TABLE_ROW).child(Node::new(node::TABLE_CELL).child(content)))])
    };
    assert!(warned(&cell(p("a").prop(prop::ID, "i")), prop::ID));
    assert!(warned(
        &cell(p("a").prop("fb2:attr:style", "s")),
        "fb2:attr:style"
    ));
    assert!(!warned(&cell(p("a")), prop::ID));
    assert!(!warned(&document([p("a").prop(prop::ID, "i")]), prop::ID));

    let note = |id: &str| {
        document([Node::new(node::FOOTNOTE_DEF)
            .prop(prop::LABEL, "1")
            .prop(prop::ID, id)
            .child(p("x"))])
    };
    assert!(warned(&note("n1"), prop::LABEL));
    assert!(!warned(&note("1"), prop::LABEL));

    let mut doc = document([p("a")]);
    for (name, is_lost) in [("i", false), ("other.png", true)] {
        doc.resources.insert(
            ResourceId::from_string("i"),
            Resource::new("image/png", Vec::new()).with_name(name),
        );
        assert_eq!(warned(&doc, "name"), is_lost, "{name}");
    }
}
