#![no_main]

//! Text of a document written as a man page and read back is the same.
//!
//! The text may contain anything that looks like markup. What a man page can't
//! hold, line breaks and control characters, is left out, and so are spaces at the
//! ends and in a row, which filling removes.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};

#[derive(Arbitrary, Debug)]
enum FuzzInlineKind {
    Plain,
    Bold,
    Italic,
    Code,
    Link,
}

#[derive(Arbitrary, Debug)]
struct FuzzInline {
    text: String,
    kind: FuzzInlineKind,
}

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Paragraph(Vec<FuzzInline>),
    Heading(bool, Vec<FuzzInline>),
    List(bool, Vec<Vec<FuzzInline>>),
}

fn clean(s: &str) -> Option<String> {
    let text: String = s.chars().filter(|c| !c.is_control()).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

fn text(s: String) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, s)
}

fn inline(fuzz: &FuzzInline) -> Option<Node> {
    let content = clean(&fuzz.text)?;
    Some(match fuzz.kind {
        FuzzInlineKind::Plain => text(content),
        FuzzInlineKind::Bold => Node::new(node::STRONG).child(text(content)),
        FuzzInlineKind::Italic => Node::new(node::EMPHASIS).child(text(content)),
        FuzzInlineKind::Code => Node::new(node::CODE).prop(prop::CONTENT, content),
        FuzzInlineKind::Link => Node::new(node::LINK)
            .prop(prop::URL, "https://example.com")
            .child(text(content)),
    })
}

fn inlines(fuzz: &[FuzzInline]) -> Option<Vec<Node>> {
    let nodes: Vec<Node> = fuzz.iter().filter_map(inline).collect();
    (!nodes.is_empty()).then_some(nodes)
}

fn paragraph(fuzz: &[FuzzInline]) -> Option<Node> {
    Some(Node::new(node::PARAGRAPH).children(inlines(fuzz)?))
}

fn block(fuzz: &FuzzBlock) -> Option<Node> {
    Some(match fuzz {
        FuzzBlock::Paragraph(content) => paragraph(content)?,
        FuzzBlock::Heading(sub, content) => {
            // Links don't fit in a heading, which adds their URL to the text.
            let mut nodes = inlines(content)?;
            nodes.retain(|n| n.kind.as_str() != node::LINK);
            Node::new(node::HEADING)
                .prop(prop::LEVEL, 1 + i64::from(*sub))
                .children(nodes)
        }
        FuzzBlock::List(ordered, items) => {
            let items = items
                .iter()
                .filter_map(|item| Some(Node::new(node::LIST_ITEM).child(paragraph(item)?)));
            Node::new(node::LIST)
                .prop(prop::ORDERED, *ordered)
                .children(items.collect::<Vec<_>>())
        }
    })
}

fn collect_text(nodes: &[Node], out: &mut String) {
    for node in nodes {
        if let Some(content) = node.props.get_str(prop::CONTENT) {
            out.push_str(content);
        }
        if node.kind.as_str() == node::SOFT_BREAK {
            out.push(' ');
        }
        collect_text(&node.children, out);
    }
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let content = Node::new(node::DOCUMENT)
        .children(blocks.iter().filter_map(block).collect::<Vec<_>>());
    let doc = Document::new().with_content(content);
    let source = man_fmt::rescribe::emit(&doc).unwrap().value;
    let source = String::from_utf8(source).unwrap();
    let again = man_fmt::rescribe::parse(&source).unwrap().value;

    let (mut before, mut after) = (String::new(), String::new());
    collect_text(&doc.content.children, &mut before);
    collect_text(&again.content.children, &mut after);
    assert_eq!(before, after, "{source}");
});
