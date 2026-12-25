//! Compares the words read from each fixture with pandoc's, which must be the same except where
//! [`DIFFERENT`] says why not.
//!
//! Needs `pandoc` on the PATH, so it runs only on request:
//!
//! ```text
//! cargo test -q -p vimwiki-fmt --test pandoc_harness -- --ignored
//! ```

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use rescribe_format_api::Parse;
use vimwiki_fmt::ast::{Block, Inline, TableRow, VimwikiDoc};

/// Fixtures that vimwiki and pandoc read differently. The fixtures follow vimwiki.
const DIFFERENT: &[(&str, &str)] = &[
    ("comment-inline", "pandoc knows no comments within a line"),
    (
        "comment-multiline",
        "pandoc knows no comments within a line",
    ),
    ("adv-unclosed-comment", "pandoc knows no unclosed comments"),
    ("html-tags", "pandoc knows no HTML tags"),
    ("oracle", "pandoc drops `{{{code}}}` within a line"),
    ("math-block", "pandoc's plain text renders TeX"),
    ("math-block-environment", "pandoc's plain text renders TeX"),
    ("math-inline", "pandoc's plain text renders TeX"),
    (
        "placeholders-in-text",
        "pandoc reads placeholders only at the top",
    ),
    ("rare-plainhtml", "pandoc knows no %plainhtml"),
];

fn pandoc_plain(input: &str) -> String {
    let mut child = Command::new("pandoc")
        .args(["--from", "vimwiki", "--to", "plain", "--wrap", "none"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("pandoc on the PATH");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input.as_bytes())
        .expect("write to pandoc");
    let output = child.wait_with_output().expect("pandoc output");
    assert!(output.status.success(), "pandoc failed on {input:?}");
    String::from_utf8(output.stdout).expect("pandoc writes UTF-8")
}

fn words_from_str(s: &str, out: &mut Vec<String>) {
    for w in s.split_whitespace() {
        let word: String = w.chars().filter(|c| c.is_alphabetic()).collect();
        if word.len() >= 2 {
            out.push(word.to_lowercase());
        }
    }
}

fn words_from_inlines(inlines: &[Inline], out: &mut Vec<String>) {
    for inline in inlines {
        match inline {
            Inline::Text(s, _) | Inline::Code(s, _, _) | Inline::Math(s, _) | Inline::Url(s, _) => {
                words_from_str(s, out);
            }
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Superscript(children, _)
            | Inline::Subscript(children, _) => words_from_inlines(children, out),
            Inline::Link {
                url, description, ..
            } => match description {
                Some(description) => words_from_inlines(description, out),
                None => words_from_str(url, out),
            },
            Inline::Tags(tags, _) => {
                for tag in tags {
                    words_from_str(tag, out);
                }
            }
            Inline::Keyword(word, _) => words_from_str(word, out),
            Inline::Image { alt, .. } => words_from_str(alt.as_deref().unwrap_or_default(), out),
            Inline::SoftBreak(_)
            | Inline::Html(..)
            | Inline::Comment { .. }
            | Inline::Placeholder { .. } => {}
        }
    }
}

fn words_from_blocks(blocks: &[Block], out: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                words_from_inlines(inlines, out);
            }
            Block::Blockquote { blocks, .. } => words_from_blocks(blocks, out),
            Block::CodeBlock { content, .. } | Block::MathBlock { content, .. } => {
                words_from_str(content, out);
            }
            Block::List { items, .. } => {
                for item in items {
                    words_from_blocks(&item.blocks, out);
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    if let TableRow::Cells { cells, .. } = row {
                        for cell in cells {
                            words_from_inlines(&cell.inlines, out);
                        }
                    }
                }
            }
            Block::DefinitionList { items, .. } => {
                for item in items {
                    words_from_inlines(&item.term, out);
                    for definition in &item.definitions {
                        words_from_inlines(&definition.inlines, out);
                    }
                }
            }
            Block::HorizontalRule { .. }
            | Block::Placeholder { .. }
            | Block::PlainHtml { .. }
            | Block::Comment { .. } => {}
        }
    }
}

#[test]
#[ignore = "needs pandoc"]
fn words_equal_pandocs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/vimwiki");
    let mut checked = 0;
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(root).expect("fixtures/vimwiki") {
        let path = entry.expect("directory entry").path();
        let Ok(input) = std::fs::read_to_string(path.join("input.wiki")) else {
            continue;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if DIFFERENT.iter().any(|(known, _)| *known == name) {
            continue;
        }
        let mut ours = Vec::new();
        words_from_blocks(&VimwikiDoc::parse(input.as_bytes()).0.blocks, &mut ours);
        let mut theirs = Vec::new();
        words_from_str(&pandoc_plain(&input), &mut theirs);
        ours.sort();
        theirs.sort();
        checked += 1;
        if ours != theirs {
            failures.push(format!("{name}\n  ours:   {ours:?}\n  pandoc: {theirs:?}"));
        }
    }
    assert!(checked > 50, "only {checked} fixtures were compared");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
