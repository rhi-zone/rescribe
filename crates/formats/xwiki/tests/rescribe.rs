//! Conversion to and from `rescribe::Document`.
#![cfg(feature = "rescribe")]

use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};
use xwiki::rescribe::{emit, parse};

fn text(content: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, content)
}

fn paragraph(children: impl IntoIterator<Item = Node>) -> Node {
    Node::new(node::PARAGRAPH).children(children)
}

fn reference(label: &str) -> Node {
    Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, label)
}

fn definition(label: &str, children: Vec<Node>) -> Node {
    Node::new(node::FOOTNOTE_DEF)
        .prop(prop::LABEL, label)
        .child(paragraph(children))
}

fn document(children: Vec<Node>) -> Document {
    Document::new().with_content(Node::new(node::DOCUMENT).children(children))
}

/// The source, and the number of warnings.
fn written(children: Vec<Node>) -> (String, usize) {
    let result = emit(&document(children)).expect("emit");
    let source = String::from_utf8(result.value).expect("UTF-8");
    (source, result.warnings.len())
}

fn read(source: &str) -> Vec<Node> {
    parse(source).expect("parse").value.content.children
}

fn through_document(source: &str) -> String {
    let doc = parse(source).expect("parse").value;
    String::from_utf8(emit(&doc).expect("emit").value).expect("UTF-8")
}

#[test]
fn footnotes() {
    let (source, warnings) = written(vec![
        paragraph([text("x"), reference("1")]),
        definition("1", vec![text("note")]),
    ]);
    assert_eq!(source, "x{{footnote}}note{{/footnote}}\n");
    assert_eq!(warnings, 0);
    assert_eq!(through_document(&source), source);
}

#[test]
fn circular_footnotes_end() {
    let (source, warnings) = written(vec![
        paragraph([text("x"), reference("1")]),
        definition("1", vec![text("see "), reference("1")]),
    ]);
    assert_eq!(source, "x{{footnote}}see [1]{{/footnote}}\n");
    assert_eq!(warnings, 1);

    let (source, _) = written(vec![
        paragraph([reference("a")]),
        definition("a", vec![text("first "), reference("b")]),
        definition("b", vec![text("second "), reference("a")]),
    ]);
    assert!(source.contains("first ") && source.contains("second "));
}

#[test]
fn repeated_footnotes_do_not_multiply() {
    let mut nodes = vec![paragraph([reference("0")])];
    for i in 0..30 {
        let next = (i + 1).to_string();
        nodes.push(definition(
            &i.to_string(),
            vec![reference(&next), reference(&next)],
        ));
    }
    assert!(written(nodes).0.len() < 5_000);
}

#[test]
fn unreferenced_footnote_is_kept() {
    let (source, warnings) = written(vec![definition("1", vec![text("orphan")])]);
    assert!(source.contains("orphan"), "{source:?}");
    assert_eq!(warnings, 1);
}

#[test]
fn math_source_is_kept() {
    let math = Node::new("math_inline").prop("math:source", "x^2");
    let (source, warnings) = written(vec![paragraph([text("a "), math])]);
    assert_eq!(source, "a {{formula}}x^2{{/formula}}\n");
    assert_eq!(warnings, 0);
    let formula = &read(&source)[0].children[1];
    assert_eq!(formula.kind.as_str(), "math_inline");
    assert_eq!(formula.props.get_str("math:source"), Some("x^2"));
}

#[test]
fn raw_latex_keeps_its_end() {
    let raw = Node::new(node::RAW_INLINE)
        .prop(prop::FORMAT, "latex")
        .prop(prop::CONTENT, "\\textbf{x}");
    let (source, warnings) = written(vec![paragraph([text("a "), raw, text(" b")])]);
    assert!(warnings > 0);
    let children = &read(&source)[0].children;
    let content: Vec<_> = children
        .iter()
        .filter_map(|n| n.props.get_str(prop::CONTENT))
        .collect();
    assert_eq!(content, ["a ", "\\textbf{x}", " b"], "{source:?}");
}

#[test]
fn code_does_not_swallow_what_follows() {
    let code = Node::new(node::CODE_BLOCK).prop(prop::CONTENT, "{{The TeX}book}");
    let (source, warnings) = written(vec![code, paragraph([text("after")])]);
    assert!(warnings > 0);
    let blocks = read(&source);
    assert_eq!(blocks.len(), 2, "{source:?}");
    assert_eq!(
        blocks[1].children[0].props.get_str(prop::CONTENT),
        Some("after")
    );
}

#[test]
fn quote_that_the_macro_cannot_hold() {
    let code = Node::new(node::CODE_BLOCK)
        .prop(prop::CONTENT, "{{/quote}}")
        .prop("xwiki:verbatim", true);
    let quote = Node::new(node::BLOCKQUOTE).child(code);
    let (source, warnings) = written(vec![quote, paragraph([text("after")])]);
    assert!(warnings > 0);
    let blocks = read(&source);
    assert_eq!(blocks.len(), 2, "{source:?}");
    let code = &blocks[0].children[0];
    assert_eq!(code.props.get_str(prop::CONTENT), Some("{{/quote}}"));
}

#[test]
fn losses_are_reported() {
    let item = Node::new(node::LIST_ITEM)
        .prop(prop::CHECKED, true)
        .child(paragraph([text("a")]));
    assert_eq!(written(vec![Node::new(node::LIST).child(item)]).1, 1);

    let mut doc = document(vec![paragraph([text("a")])]);
    doc.metadata.set("title", "T");
    assert_eq!(emit(&doc).expect("emit").warnings.len(), 1);
}

#[test]
fn general_properties_become_parameters() {
    let heading = Node::new(node::HEADING)
        .prop(prop::LEVEL, 1i64)
        .prop(prop::ID, "top")
        .prop(prop::STYLE_COLOR, "red")
        .child(text("T"));
    let (source, warnings) = written(vec![heading]);
    assert_eq!(source, "(% id=\"top\" style=\"color: red\" %)\n= T =\n");
    assert_eq!(warnings, 0);
    let heading = &read(&source)[0];
    assert_eq!(heading.props.get_str(prop::ID), Some("top"));
    assert_eq!(heading.props.get_str(prop::STYLE_COLOR), Some("red"));
}

#[test]
fn parameters_survive_the_document() {
    for source in [
        "|(% colspan=\"1\" %)x\n",
        "|(% colspan=\"2\" %)x\n",
        "(% style=\"color:red;margin:0\" %)\npara\n",
        "(% start=\"3\" %)\n1. a\n",
    ] {
        assert_eq!(through_document(source), source);
    }
}

#[test]
fn quotes_report_their_diagnostics() {
    let result = parse("{{quote}}\na **b\n{{/quote}}").expect("parse");
    assert_eq!(result.warnings.len(), 1);
}

#[test]
fn deep_nesting() {
    let nested = |n: usize| format!("{}deep{}\n", "(((\n".repeat(n), "\n)))".repeat(n));
    let source = nested(200);
    assert_eq!(through_document(&source), source);
    assert!(through_document(&nested(50_000)).contains("deep"));

    let mut inner = text("deep");
    for _ in 0..500 {
        inner = Node::new(node::DIV).child(inner);
    }
    let (source, warnings) = written(vec![inner]);
    assert!(source.contains("deep"));
    assert_eq!(warnings, 1);
}
