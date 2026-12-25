//! Checks against pandoc that no text is lost. Needs pandoc 3.6 or later, so it
//! is ignored by default:
//!
//!   cargo test -p pod-fmt --test pandoc_harness -- --ignored

use pod_fmt::Parse;
use pod_fmt::ast::{Block, PodDoc, collect_inline_text};
use std::path::Path;
use std::process::Command;

/// Inputs that pandoc reads against perlpodspec.
const EXCLUDED: &[&str] = &[
    // It takes a `=cut` for text unless a blank line precedes it.
    "adv-command-without-blank",
    // It ignores `=encoding`.
    "rare-encoding-latin1",
];

fn text(blocks: &[Block], out: &mut String) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                out.push_str(&collect_inline_text(inlines));
            }
            Block::List { items, .. } => {
                for item in items {
                    text(&item.blocks, out);
                }
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    out.push_str(&collect_inline_text(&item.term));
                    text(&item.desc, out);
                }
            }
            Block::BlockQuote { blocks, .. } | Block::Region { blocks, .. } => text(blocks, out),
            Block::CodeBlock { content, .. }
            | Block::RawBlock { content, .. }
            | Block::ForBlock { content, .. }
            | Block::Command { text: content, .. }
            | Block::NonPod { content, .. } => out.push_str(content),
            Block::Encoding { .. } => {}
        }
    }
}

fn letters(s: &str) -> impl Iterator<Item = char> {
    s.chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
}

/// Everything pandoc renders has to be in our tree, in the same order. The tree
/// has more, like code outside POD.
#[test]
#[ignore = "needs pandoc"]
fn no_text_is_lost() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/pod");
    let mut compared = 0;
    for entry in std::fs::read_dir(fixtures).unwrap() {
        let dir = entry.unwrap().path();
        let input = dir.join("input.pod");
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        if !input.exists() || EXCLUDED.contains(&name.as_str()) {
            continue;
        }
        let pandoc = Command::new("pandoc")
            .args(["-f", "pod", "-t", "plain", "--wrap=none"])
            .arg(&input)
            .output()
            .expect("pandoc runs");
        // It rejects malformed documents.
        if !pandoc.status.success() {
            continue;
        }
        let (doc, _) = PodDoc::parse(&std::fs::read(&input).unwrap());
        let mut ours = String::new();
        text(&doc.blocks, &mut ours);
        let theirs = String::from_utf8(pandoc.stdout).unwrap();
        let mut remaining = letters(&ours);
        assert!(
            letters(&theirs).all(|c| remaining.any(|o| o == c)),
            "{name}: pandoc has text that is missing here\npandoc: {theirs}\nours: {ours}"
        );
        compared += 1;
    }
    assert!(compared > 30, "compared only {compared} fixtures");
}
