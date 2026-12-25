#![no_main]
//! Text put anywhere in a document is still there, as text, after writing it as TWiki and
//! reading that back.
use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};

#[derive(Arbitrary, Debug)]
enum FuzzInline {
    Text(String),
    Code(String),
    Strong(Vec<FuzzInline>),
    Emphasis(Vec<FuzzInline>),
    Strikeout(Vec<FuzzInline>),
    Link(String),
}

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Paragraph(Vec<FuzzInline>),
    Heading(u8, Vec<FuzzInline>),
    List(bool, Vec<Vec<FuzzInline>>),
    Table(Vec<Vec<Vec<FuzzInline>>>),
    Quote(Vec<Vec<FuzzInline>>),
}

fn text(s: &str) -> Node {
    Node::new(node::TEXT).prop(prop::CONTENT, s)
}

fn inlines(content: &[FuzzInline]) -> Vec<Node> {
    content
        .iter()
        .map(|inline| match inline {
            FuzzInline::Text(s) => text(s),
            FuzzInline::Code(s) => Node::new(node::CODE).prop(prop::CONTENT, s.as_str()),
            FuzzInline::Strong(c) => Node::new(node::STRONG).children(inlines(c)),
            FuzzInline::Emphasis(c) => Node::new(node::EMPHASIS).children(inlines(c)),
            FuzzInline::Strikeout(c) => Node::new(node::STRIKEOUT).children(inlines(c)),
            FuzzInline::Link(s) => Node::new(node::LINK)
                .prop(prop::URL, "http://example.org/")
                // An empty label is the short form, which shows the target.
                .child(text(&format!("x{s}"))),
        })
        .collect()
}

fn paragraph(content: &[FuzzInline]) -> Node {
    Node::new(node::PARAGRAPH).children(inlines(content))
}

fn block(block: &FuzzBlock) -> Node {
    match block {
        FuzzBlock::Paragraph(content) => paragraph(content),
        FuzzBlock::Heading(level, content) => Node::new(node::HEADING)
            .prop(prop::LEVEL, i64::from(level % 6) + 1)
            .children(inlines(content)),
        FuzzBlock::List(ordered, items) => {
            let items = items
                .iter()
                .map(|item| Node::new(node::LIST_ITEM).child(paragraph(item)));
            Node::new(node::LIST)
                .prop(prop::ORDERED, *ordered)
                .children(items)
        }
        FuzzBlock::Table(rows) => {
            let rows = rows.iter().map(|row| {
                let cells = row
                    .iter()
                    .map(|cell| Node::new(node::TABLE_CELL).children(inlines(cell)));
                Node::new(node::TABLE_ROW).children(cells)
            });
            Node::new(node::TABLE).children(rows)
        }
        FuzzBlock::Quote(paragraphs) => {
            Node::new(node::BLOCKQUOTE).children(paragraphs.iter().map(|p| paragraph(p)))
        }
    }
}

fn collect_text(node: &Node, out: &mut String) {
    if matches!(node.kind.as_str(), node::TEXT | node::CODE)
        && let Some(content) = node.props.get_str(prop::CONTENT)
    {
        out.push_str(content);
    }
    for child in &node.children {
        collect_text(child, out);
    }
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let content = Node::new(node::DOCUMENT).children(blocks.iter().map(block));
    let document = Document::new().with_content(content);
    let written = twiki::rescribe::emit(&document).expect("emit").value;
    let written = String::from_utf8(written).expect("UTF-8");
    let read = twiki::rescribe::parse(&written).expect("parse").value;

    let (mut before, mut after) = (String::new(), String::new());
    collect_text(&document.content, &mut before);
    collect_text(&read.content, &mut after);
    assert_eq!(before, after, "{written}");
});
