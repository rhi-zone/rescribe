#![no_main]

//! The text of any rescribe document survives being written as Markua and read
//! back, whatever markup it looks like.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};

#[derive(Arbitrary, Debug)]
enum FuzzInlineKind {
    Plain,
    Bold,
    Italic,
    Strikethrough,
    Underline,
    Superscript,
}

#[derive(Arbitrary, Debug)]
struct FuzzInline {
    text: String,
    kind: FuzzInlineKind,
}

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Paragraph { inlines: Vec<FuzzInline> },
    Heading { level: u8, inlines: Vec<FuzzInline> },
    List { ordered: bool, items: Vec<Vec<FuzzInline>> },
}

fn make_inline(inline: &FuzzInline) -> Option<Node> {
    // Control characters have no notation in Markua.
    let text: String = inline.text.chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() {
        return None;
    }
    let leaf = Node::new(node::TEXT).prop(prop::CONTENT, text);
    let kind = match inline.kind {
        FuzzInlineKind::Plain => return Some(leaf),
        FuzzInlineKind::Bold => node::STRONG,
        FuzzInlineKind::Italic => node::EMPHASIS,
        FuzzInlineKind::Strikethrough => node::STRIKEOUT,
        FuzzInlineKind::Underline => node::UNDERLINE,
        FuzzInlineKind::Superscript => node::SUPERSCRIPT,
    };
    Some(Node::new(kind).child(leaf))
}

fn make_inlines(kind: &str, inlines: &[FuzzInline]) -> Node {
    Node::new(kind).children(inlines.iter().filter_map(make_inline))
}

fn make_block(block: &FuzzBlock) -> Node {
    match block {
        FuzzBlock::Paragraph { inlines } => make_inlines(node::PARAGRAPH, inlines),
        FuzzBlock::Heading { level, inlines } => {
            make_inlines(node::HEADING, inlines).prop(prop::LEVEL, i64::from(level % 6) + 1)
        }
        FuzzBlock::List { ordered, items } => Node::new(node::LIST)
            .prop(prop::ORDERED, *ordered)
            .children(items.iter().map(|item| {
                Node::new(node::LIST_ITEM).child(make_inlines(node::PARAGRAPH, item))
            })),
    }
}

fn extract_text(node: &Node, out: &mut String) {
    if node.kind.as_str() == node::TEXT {
        out.push_str(node.props.get_str(prop::CONTENT).unwrap_or_default());
    }
    for child in &node.children {
        extract_text(child, out);
    }
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let root = Node::new(node::DOCUMENT).children(blocks.iter().map(make_block));
    let doc = Document::new().with_content(root);

    let emitted = markua::rescribe::emit(&doc).expect("every document can be written");
    let source = String::from_utf8(emitted.value).expect("the output is UTF-8");
    let parsed = markua::rescribe::parse(&source).expect("every string can be read");

    let (mut before, mut after) = (String::new(), String::new());
    extract_text(&doc.content, &mut before);
    extract_text(&parsed.value.content, &mut after);
    assert_eq!(before, after, "Markua: {source:?}");
});
