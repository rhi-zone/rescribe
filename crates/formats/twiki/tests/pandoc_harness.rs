//! Compares the text and block structure of a sample with pandoc's TWiki reader.

use rescribe_format_api::{Emit, Parse};
use twiki::{Block, TwikiDoc};

const SAMPLE: &str = r#"---+ Main Title

This is a paragraph with *bold* and _italic_ text.

---++ Section Two

   * Item one
   * Item two
   * Item three

| *Name* | *Age* |
| Alice | 30 |
| Bob | 25 |

<verbatim>
fn main() {}
</verbatim>

Visit [[https://example.com][Example Site]].
"#;

#[test]
fn sample_round_trips() {
    let (doc, diagnostics) = TwikiDoc::parse(SAMPLE.as_bytes());
    assert!(diagnostics.is_empty());
    let (again, _) = TwikiDoc::parse(&doc.emit());
    assert_eq!(doc.strip_spans(), again.strip_spans());
}

/// Requires `pandoc` on PATH.
#[test]
#[ignore]
fn blocks_match_pandoc() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut pandoc = Command::new("pandoc")
        .args(["-f", "twiki", "-t", "native"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("pandoc on PATH");
    pandoc
        .stdin
        .take()
        .expect("piped")
        .write_all(SAMPLE.as_bytes())
        .expect("pandoc reads its input");
    let output = pandoc.wait_with_output().expect("pandoc runs");
    assert!(output.status.success());
    let native = String::from_utf8(output.stdout).expect("pandoc writes UTF-8");

    // Each block of a native document is on a line that starts with `[ ` or `, `.
    let theirs: Vec<&str> = native
        .lines()
        .filter_map(|line| line.strip_prefix("[ ").or_else(|| line.strip_prefix(", ")))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    let (doc, _) = TwikiDoc::parse(SAMPLE.as_bytes());
    let ours: Vec<&str> = doc
        .blocks
        .iter()
        .map(|block| match block {
            Block::Paragraph { .. } => "Para",
            Block::Heading { .. } => "Header",
            Block::List { .. } => "BulletList",
            Block::Table { .. } => "Table",
            Block::CodeBlock { .. } => "CodeBlock",
            other => panic!("not in the sample: {other:?}"),
        })
        .collect();
    assert_eq!(ours, theirs);
}
