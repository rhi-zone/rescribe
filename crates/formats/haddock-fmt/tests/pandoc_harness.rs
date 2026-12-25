//! Comparison with pandoc, whose Haddock reader uses haddock-library.

use std::io::Write;
use std::process::{Command, Stdio};

/// Pandoc's native output, or `None` if pandoc isn't available.
fn pandoc(input: &str) -> Option<String> {
    let mut child = Command::new("pandoc")
        .args(["--from", "haddock", "--to", "plain", "--wrap", "preserve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    let output = child.wait_with_output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[test]
#[ignore = "needs pandoc"]
fn pandoc_agrees_on_text() {
    for input in [
        "= Title =\n",
        "a /b/\nc\n",
        "foo\n* no list\n",
        "@deprecated text\n",
        "text \\@since\n",
    ] {
        let Some(expected) = pandoc(input) else {
            return;
        };
        let (doc, _) = haddock_fmt::parse(input);
        let text: String = doc
            .blocks
            .iter()
            .map(|block| match block {
                haddock_fmt::Block::Heading { inlines, .. }
                | haddock_fmt::Block::Paragraph { inlines, .. } => {
                    haddock_fmt::collect_inline_text(inlines)
                }
                other => panic!("unexpected block {other:?}"),
            })
            .collect();
        assert_eq!(expected.replace('_', "").trim(), text.trim(), "{input:?}");
    }
}
