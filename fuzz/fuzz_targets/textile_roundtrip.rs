#![no_main]

//! Text and code of an arbitrary `Document` survive being written as Textile
//! and read back.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};

#[derive(Arbitrary, Debug, Clone, Copy)]
enum FuzzInlineKind {
    Plain,
    Strong,
    Emphasis,
    Strikeout,
    Underline,
    Superscript,
    Subscript,
    Link,
    Code,
}

#[derive(Arbitrary, Debug)]
struct FuzzInline {
    text: String,
    kind: FuzzInlineKind,
}

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Paragraph(Vec<FuzzInline>),
    Heading(u8, Vec<FuzzInline>),
    List(bool, Vec<Vec<FuzzInline>>),
    Blockquote(Vec<FuzzInline>),
    Table(Vec<Vec<FuzzInline>>),
}

fn inlines(inlines: &[FuzzInline]) -> Vec<Node> {
    inlines
        .iter()
        .filter(|inline| !inline.text.is_empty())
        .map(|inline| {
            let text = Node::new(node::TEXT).prop(prop::CONTENT, inline.text.clone());
            let kind = match inline.kind {
                FuzzInlineKind::Plain => return text,
                FuzzInlineKind::Code => {
                    // Code has no escapes; what it can't hold isn't tested.
                    let word: String = inline
                        .text
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .collect();
                    return Node::new(node::CODE).prop(prop::CONTENT, format!("c{word}"));
                }
                FuzzInlineKind::Link => {
                    return Node::new(node::LINK)
                        .prop(prop::URL, "http://example.com/")
                        .child(text);
                }
                FuzzInlineKind::Strong => node::STRONG,
                FuzzInlineKind::Emphasis => node::EMPHASIS,
                FuzzInlineKind::Strikeout => node::STRIKEOUT,
                FuzzInlineKind::Underline => node::UNDERLINE,
                FuzzInlineKind::Superscript => node::SUPERSCRIPT,
                FuzzInlineKind::Subscript => node::SUBSCRIPT,
            };
            Node::new(kind).child(text)
        })
        .collect()
}

fn block(block: &FuzzBlock) -> Node {
    let paragraph = |content: &[FuzzInline]| Node::new(node::PARAGRAPH).children(inlines(content));
    match block {
        FuzzBlock::Paragraph(content) => paragraph(content),
        FuzzBlock::Heading(level, content) => Node::new(node::HEADING)
            .prop(prop::LEVEL, i64::from(level % 6) + 1)
            .children(inlines(content)),
        FuzzBlock::List(ordered, items) => Node::new(node::LIST)
            .prop(prop::ORDERED, *ordered)
            .children(
                items
                    .iter()
                    .map(|item| Node::new(node::LIST_ITEM).child(paragraph(item))),
            ),
        FuzzBlock::Blockquote(content) => Node::new(node::BLOCKQUOTE).child(paragraph(content)),
        FuzzBlock::Table(cells) => Node::new(node::TABLE).child(
            Node::new(node::TABLE_ROW).children(
                cells
                    .iter()
                    .map(|cell| Node::new(node::TABLE_CELL).children(inlines(cell))),
            ),
        ),
    }
}

fn text(node: &Node) -> String {
    let mut out = String::new();
    if matches!(node.kind.as_str(), node::TEXT | node::CODE) {
        out.push_str(node.props.get_str(prop::CONTENT).unwrap_or_default());
    }
    for child in &node.children {
        out.push_str(&text(child));
    }
    out
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let root = Node::new(node::DOCUMENT).children(blocks.iter().map(block));
    let doc = Document::new().with_content(root);
    let Ok(written) = textile_fmt::rescribe::emit(&doc) else {
        return;
    };
    let output = String::from_utf8(written.value).expect("output is UTF-8");
    let Ok(read) = textile_fmt::rescribe::parse(&output) else {
        return;
    };
    // What a warning was given for may have changed.
    if written.warnings.is_empty() {
        assert_eq!(text(&doc.content), text(&read.value.content), "{output:?}");
    }
});
