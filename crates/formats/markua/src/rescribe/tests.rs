use super::{emit, parse};
use rescribe_core::{Document, Node, PropValue};
use rescribe_std::builder::doc;
use rescribe_std::{node, prop};

fn output(doc: &Document) -> String {
    String::from_utf8(emit(doc).unwrap().value).unwrap()
}

fn text(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content)
}

#[test]
fn emits_what_it_parses() {
    for input in [
        "# Title\n",
        "a **b** *c* ~~d~~ ~e~ ^f^ `g` `h`$ `i`@\n",
        "- one\n- two\n",
        "3. one\n\n4. two\n",
        "```rust x\ncode\n```\n",
        "> quoted\n",
        "A> aside\n",
        "{aside, id: x}\ntext\n{/aside}\n",
        "{#x, class: y}\n# Title\n",
        "a word{i: \"x\"} and [two words]{#y}\n",
        "[a]\n\n[a]: /url \"title\"\n",
        "x[^n]\n\n[^n]: note\n",
        "x[^^n]\n\n[^^n]: note\n",
        "| a | b |\n| :-- | --: |\n| c | d |\n",
        "term\n: one\n: two\n",
        "{pagebreak}\n\n* * *\n",
        "{\ntitle: Book\n}\n\n{frontmatter}\n\ntext\n",
        "{quiz}\n? q\na) x\nB) y\n! z\n{/quiz}\n",
        ":smile: ____ <https://a.b> <b>x</b>\n",
        "<div>\nx\n</div>\n",
        "```$\na^2\n```\n\n~~~asciimath x\nb\n~~~\n\n{format: latexmath}\n```\nc\n```\n",
        "{quiz}\n{words: 5}\n? q\n! *a*\n!\n! b\n% c\n%\n% d\n{/quiz}\n",
        "{a: b, c}\n",
        "{\n\"a\": [1, 2],\n}\n\ntext\n",
    ] {
        let doc = parse(input).unwrap().value;
        assert_eq!(output(&doc), input);
    }
}

#[test]
fn unresolved_references_are_text() {
    let doc = parse("[a] [b][c]").unwrap().value;
    let mut content = String::new();
    for node in &doc.content.children[0].children {
        content.push_str(node.props.get_str(prop::CONTENT).unwrap());
    }
    assert_eq!(content, "[a] [b][c]");
}

#[test]
fn parser_diagnostics_become_warnings() {
    assert!(parse("{nonsense}").unwrap().has_warnings());
    assert!(!parse("fine").unwrap().has_warnings());
}

#[test]
fn builder_documents() {
    let doc = doc(|d| {
        d.heading(2, |h| h.text("Subtitle"))
            .para(|p| p.link("https://example.com", |l| l.text("click")))
            .bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two")))
            .ordered_list(|l| l.item(|i| i.text("first")).item(|i| i.text("second")))
            .blockquote(|b| b.para(|p| p.text("quoted")))
    });
    assert_eq!(
        output(&doc),
        "## Subtitle\n\n[click](https://example.com)\n\n- one\n- two\n\n\
         1. first\n2. second\n\n> quoted\n"
    );
}

#[test]
fn underline_needs_its_setting() {
    let underline = Node::new(node::UNDERLINE).child(text("x"));
    let root = Node::new(node::DOCUMENT).child(Node::new(node::PARAGRAPH).child(underline));
    let doc = Document::new().with_content(root);
    let markua = output(&doc);
    assert_eq!(markua, "{\nitalicize-underlines: false\n}\n\n_x_\n");
    let node = &parse(&markua).unwrap().value.content.children[1].children[0];
    assert_eq!(node.kind.as_str(), node::UNDERLINE);
}

#[test]
fn unknown_nodes_keep_their_content_and_warn() {
    let node = Node::new("other:thing").child(Node::new(node::PARAGRAPH).child(text("kept")));
    let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(node));
    let result = emit(&doc).unwrap();
    assert_eq!(result.value, b"kept\n");
    assert!(result.has_warnings());
}

#[test]
fn inline_notes_get_a_definition() {
    let note = Node::new(node::FOOTNOTE_REF).child(Node::new(node::PARAGRAPH).child(text("n")));
    let para = Node::new(node::PARAGRAPH).children([text("x"), note]);
    let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(para));
    assert_eq!(output(&doc), "x[^note-1]\n\n[^note-1]: n\n");
}

fn document(children: impl IntoIterator<Item = Node>) -> Document {
    Document::new().with_content(Node::new(node::DOCUMENT).children(children))
}

fn para(children: impl IntoIterator<Item = Node>) -> Node {
    Node::new(node::PARAGRAPH).children(children)
}

#[test]
fn settings_become_metadata() {
    let doc = parse("{title: A}\n\n{\ntitle: B\n\"list\": [\n  \"x\",\n  \"y\",\n],\n}\n\ntext")
        .unwrap()
        .value;
    assert_eq!(doc.metadata.get_str("title"), Some("B"));
    let list = ["x", "y"].map(|item| PropValue::String(item.to_string()));
    assert_eq!(
        doc.metadata.get("list"),
        Some(&PropValue::List(list.to_vec()))
    );

    let doc = parse("{title: A}\n\ntext").unwrap().value;
    assert_eq!(doc.metadata.get_str("title"), Some("A"));
}

#[test]
fn changed_metadata_is_written() {
    let mut doc = parse("{\ntitle: A\nauthor: X\n}\n\ntext").unwrap().value;
    doc.metadata.set("title", "B");
    doc.metadata
        .set("tags", PropValue::List(vec![PropValue::Int(1)]));
    let result = emit(&doc).unwrap();
    assert!(!result.has_warnings());
    let read = parse(std::str::from_utf8(&result.value).unwrap()).unwrap();
    assert_eq!(read.value.metadata.get_str("title"), Some("B"));
    assert_eq!(read.value.metadata.get_str("author"), Some("X"));
    assert!(read.value.metadata.contains("tags"));

    doc.metadata.remove("author");
    assert!(emit(&doc).unwrap().has_warnings());
}

#[test]
fn attribute_list_without_a_target_is_kept() {
    let doc = parse("*{i: \"x\"}foo*").unwrap().value;
    let raw = &doc.content.children[0].children[0].children[0];
    assert_eq!(raw.kind.as_str(), node::RAW_INLINE);
    assert_eq!(raw.props.get_str(prop::CONTENT), Some("{i: \"x\"}"));
    assert_eq!(output(&doc), "*{i: \"x\"}foo*\n");
}

#[test]
fn attributes_do_not_move_to_other_blocks() {
    for (node, expected) in [
        (para([]).prop(prop::ID, "x"), "next\n"),
        (Node::new(node::DIV).prop(prop::ID, "x"), "next\n"),
        (
            Node::new(node::DIV)
                .prop(prop::ID, "x")
                .children([para([text("a")]), para([text("b")])]),
            "a\n\nb\n\nnext\n",
        ),
    ] {
        let result = emit(&document([node, para([text("next")])])).unwrap();
        assert_eq!(String::from_utf8(result.value).unwrap(), expected);
        assert!(!result.warnings.is_empty());
    }
}

#[test]
fn losses_are_reported() {
    let cell = |align: &str| {
        Node::new(node::TABLE_CELL)
            .prop(prop::STYLE_ALIGN, align)
            .child(text("x"))
    };
    let table = |rows: Vec<Node>| Node::new(node::TABLE).children(rows);
    let row = |cell| Node::new(node::TABLE_ROW).child(cell);
    let line_break = || Node::new(node::LINE_BREAK);
    let two_lines = || [text("a"), line_break(), text("b")];
    let item = Node::new(node::LIST_ITEM).prop(prop::ID, "x");
    let term = Node::new(node::DEFINITION_TERM).prop(prop::ID, "x");
    for node in [
        para([text("a"), line_break()]),
        para([Node::new(node::EMPHASIS).children([text("a"), line_break()])]),
        para([]),
        Node::new(node::HEADING).children(two_lines()),
        table(vec![row(Node::new(node::TABLE_CELL).children(two_lines()))]),
        table(vec![row(cell("left")), row(cell("right"))]),
        table(vec![row(cell("left")).prop("style:color", "red")]),
        Node::new(node::LIST).child(item.child(para([text("a")]))),
        Node::new(node::DEFINITION_LIST).child(term.child(text("a"))),
        Node::new(node::DIV).child(para([text("a")])),
        Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, "latex")
            .prop(prop::CONTENT, "x"),
        para([text("a")]).prop(prop::LANGUAGE, "de"),
    ] {
        let result = emit(&document([node.clone()])).unwrap();
        assert!(!result.warnings.is_empty(), "{node:?}");
    }
}
