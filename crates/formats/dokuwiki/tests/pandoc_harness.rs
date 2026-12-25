//! Compares the text this crate and pandoc read from the same input.

use std::io::Write;
use std::process::{Command, Stdio};

/// Pandoc's plain text of `input`, or `None` if pandoc isn't installed.
fn pandoc_plain(input: &str) -> Option<String> {
    let mut child = Command::new("pandoc")
        .args(["--from", "dokuwiki", "--to", "plain", "--wrap", "none"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    let output = child.wait_with_output().ok()?;
    assert!(output.status.success(), "pandoc failed on {input:?}");
    String::from_utf8(output.stdout).ok()
}

#[test]
#[ignore = "needs pandoc"]
fn same_words_as_pandoc() {
    for input in [
        "====== Title ======\n\nOne **two** //three//.\n",
        "  * a\n    * b\n  - c\n",
        "; Term\n: Definition\n",
        "| one | two |\n| three | four |\n",
        "> one\n>> two\n",
        "%%**literal**%%\n",
    ] {
        let Some(expected) = pandoc_plain(input) else {
            return;
        };
        let mut actual = String::new();
        for event in dokuwiki::events(input) {
            match event {
                dokuwiki::Event::Text(s) => actual.push_str(&s),
                dokuwiki::Event::Nowiki { content, .. } => actual.push_str(&content),
                _ => actual.push(' '),
            }
        }
        for word in actual.split_whitespace() {
            assert!(
                expected.contains(word),
                "{word:?} missing from {expected:?}"
            );
        }
    }
}
