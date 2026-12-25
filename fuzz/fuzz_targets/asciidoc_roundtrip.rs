#![no_main]

//! AsciiDoc roundtrip fuzz target.
//!
//! Generates arbitrary rescribe Documents with AsciiDoc-compatible constructs,
//! emits them with `asciidoc::rescribe`, parses them back and asserts that text
//! content is preserved unless the writer reports a loss.
//!
//! Direction: arbitrary_rescribe_doc → emit → parse → assert text preserved
//!
//! Text may contain any markup, which the writer has to escape. Only control
//! characters and spaces at the ends of the text are removed.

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
    Strikeout,
    Underline,
    SmallCaps,
    Link,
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
    BulletList { items: Vec<Vec<FuzzInline>> },
    OrderedList { items: Vec<Vec<FuzzInline>> },
}

fn sanitise(s: &str) -> Option<String> {
    let text: String = s.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn make_inline(inline: &FuzzInline) -> Option<Node> {
    let text = sanitise(&inline.text)?;
    let leaf = Node::new(node::TEXT).prop(prop::CONTENT, text.clone());
    let kind = match inline.kind {
        FuzzInlineKind::Plain => return Some(leaf),
        FuzzInlineKind::Code => {
            return Some(Node::new(node::CODE).prop(prop::CONTENT, text));
        }
        FuzzInlineKind::Link => {
            let link = Node::new(node::LINK).prop(prop::URL, "https://example.org/");
            return Some(link.child(leaf));
        }
        FuzzInlineKind::Bold => node::STRONG,
        FuzzInlineKind::Italic => node::EMPHASIS,
        FuzzInlineKind::Strikeout => node::STRIKEOUT,
        FuzzInlineKind::Underline => node::UNDERLINE,
        FuzzInlineKind::SmallCaps => node::SMALL_CAPS,
    };
    Some(Node::new(kind).child(leaf))
}

fn make_inlines(inlines: &[FuzzInline]) -> Option<Vec<Node>> {
    let nodes: Vec<Node> = inlines.iter().filter_map(make_inline).collect();
    (!nodes.is_empty()).then_some(nodes)
}

fn make_list(ordered: bool, items: &[Vec<FuzzInline>]) -> Option<Node> {
    let items: Vec<Node> = items
        .iter()
        .filter_map(|item| {
            let paragraph = Node::new(node::PARAGRAPH).children(make_inlines(item)?);
            Some(Node::new(node::LIST_ITEM).child(paragraph))
        })
        .collect();
    let list = Node::new(node::LIST).prop(prop::ORDERED, ordered);
    (!items.is_empty()).then(|| list.children(items))
}

fn make_block(block: &FuzzBlock) -> Option<Node> {
    match block {
        FuzzBlock::Paragraph { inlines } => {
            Some(Node::new(node::PARAGRAPH).children(make_inlines(inlines)?))
        }
        FuzzBlock::Heading { level, inlines } => {
            let heading = Node::new(node::HEADING).prop(prop::LEVEL, i64::from(*level % 6) + 1);
            Some(heading.children(make_inlines(inlines)?))
        }
        FuzzBlock::BulletList { items } => make_list(false, items),
        FuzzBlock::OrderedList { items } => make_list(true, items),
    }
}

fn extract_text(node: &Node, out: &mut String) {
    if matches!(node.kind.as_str(), node::TEXT | node::CODE) {
        out.push_str(node.props.get_str(prop::CONTENT).unwrap_or(""));
    }
    for child in &node.children {
        extract_text(child, out);
    }
}

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let nodes: Vec<Node> = blocks.iter().filter_map(make_block).collect();
    let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(nodes));

    let emitted = asciidoc::rescribe::emit(&doc).expect("writing doesn't fail");
    let source = String::from_utf8(emitted.value).expect("output is UTF-8");
    let parsed = asciidoc::rescribe::parse(&source).expect("parsing doesn't fail");
    if !emitted.warnings.is_empty() {
        return;
    }

    let (mut before, mut after) = (String::new(), String::new());
    extract_text(&doc.content, &mut before);
    extract_text(&parsed.value.content, &mut after);
    assert_eq!(before, after, "text changed in {source:?}");
});
