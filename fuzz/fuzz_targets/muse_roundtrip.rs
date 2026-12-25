#![no_main]

//! Muse roundtrip fuzz target: the text of a document written with
//! `muse_fmt::rescribe::emit` and read back with `muse_fmt::rescribe::parse` is
//! unchanged, including text that looks like markup.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};

// ── Fuzz-friendly inline types ────────────────────────────────────────────────

#[derive(Arbitrary, Debug, PartialEq)]
enum FuzzInlineKind {
    Plain,
    Bold,
    Italic,
    Code,
}

#[derive(Arbitrary, Debug)]
struct FuzzInline {
    text: String,
    kind: FuzzInlineKind,
}

// ── Fuzz-friendly block types ─────────────────────────────────────────────────

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Paragraph { inlines: Vec<FuzzInline> },
    Heading { level: u8, inlines: Vec<FuzzInline> },
    BulletList { items: Vec<Vec<FuzzInline>> },
    OrderedList { items: Vec<Vec<FuzzInline>> },
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Removes control characters, line breaks included: a break in text reads back
/// as a `soft_break`, which has no text.
fn sanitise(s: &str) -> Option<String> {
    let out: String = s.chars().filter(|c| !c.is_control()).collect();
    (!out.is_empty()).then_some(out)
}

fn make_para_children(inlines: &[FuzzInline]) -> Vec<Node> {
    inlines
        .iter()
        .filter_map(|fi| {
            let text = sanitise(&fi.text)?;
            let leaf = Node::new(node::TEXT).prop(prop::CONTENT, text.clone());
            Some(match fi.kind {
                FuzzInlineKind::Plain => leaf,
                FuzzInlineKind::Bold => Node::new(node::STRONG).child(leaf),
                FuzzInlineKind::Italic => Node::new(node::EMPHASIS).child(leaf),
                FuzzInlineKind::Code => Node::new(node::CODE).prop(prop::CONTENT, text),
            })
        })
        .collect()
}

fn make_list_item(inlines: &[FuzzInline]) -> Option<Node> {
    let children: Vec<Node> = inlines
        .iter()
        .filter_map(|fi| {
            let clean = sanitise(&fi.text)?;
            Some(Node::new(node::TEXT).prop(prop::CONTENT, clean))
        })
        .collect();
    if children.is_empty() {
        return None;
    }
    let para = Node::new(node::PARAGRAPH).children(children);
    Some(Node::new(node::LIST_ITEM).child(para))
}

// ── Fuzz target ───────────────────────────────────────────────────────────────

fuzz_target!(|blocks: Vec<FuzzBlock>| {
    let content_nodes: Vec<Node> = blocks
        .iter()
        .filter_map(|b| match b {
            FuzzBlock::Paragraph { inlines } => {
                let children = make_para_children(inlines);
                if children.is_empty() {
                    None
                } else {
                    Some(Node::new(node::PARAGRAPH).children(children))
                }
            }
            FuzzBlock::Heading { level, inlines } => {
                let children = make_para_children(inlines);
                if children.is_empty() {
                    return None;
                }
                // Levels 1–4 (* through ****).
                let lvl = i64::from(*level % 4) + 1;
                Some(
                    Node::new(node::HEADING)
                        .prop(prop::LEVEL, lvl)
                        .children(children),
                )
            }
            FuzzBlock::BulletList { items } => {
                let list_items: Vec<Node> =
                    items.iter().filter_map(|i| make_list_item(i)).collect();
                if list_items.is_empty() {
                    None
                } else {
                    Some(
                        Node::new(node::LIST)
                            .prop(prop::ORDERED, false)
                            .children(list_items),
                    )
                }
            }
            FuzzBlock::OrderedList { items } => {
                let list_items: Vec<Node> =
                    items.iter().filter_map(|i| make_list_item(i)).collect();
                if list_items.is_empty() {
                    None
                } else {
                    Some(
                        Node::new(node::LIST)
                            .prop(prop::ORDERED, true)
                            .children(list_items),
                    )
                }
            }
        })
        .collect();

    if content_nodes.is_empty() {
        return;
    }

    let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(content_nodes));

    // Emit to Muse bytes — must not panic.
    let Ok(emit_result) = muse_fmt::rescribe::emit(&doc) else {
        return;
    };
    let _muse_for_debug = std::str::from_utf8(&emit_result.value)
        .unwrap_or("")
        .to_string();

    // Parse back — must not panic.
    let Ok(muse_str) = std::str::from_utf8(&emit_result.value) else {
        return;
    };
    let Ok(parse_result) = muse_fmt::rescribe::parse(muse_str) else {
        return;
    };

    // All text content must survive the roundtrip.
    let text_before = extract_text(&doc.content);
    let text_after = extract_text(&parse_result.value.content);

    assert_eq!(
        text_before, text_after,
        "Muse roundtrip lost text content\n  before: {text_before:?}\n  after:  {text_after:?}\n  muse: {_muse_for_debug:?}"
    );
});

fn extract_text(node: &Node) -> String {
    let mut text = String::new();
    // TEXT nodes store content in prop::CONTENT; CODE nodes also use prop::CONTENT.
    if node.kind.as_str() == node::TEXT || node.kind.as_str() == node::CODE {
        if let Some(content) = node.props.get_str(prop::CONTENT) {
            text.push_str(content);
        }
    }
    for child in &node.children {
        text.push_str(&extract_text(child));
    }
    text
}
