//! Feeds our output to the real `pandoc`; skipped when it isn't on PATH.

use rescribe_core::{Document, Node};
use rescribe_std::{node, prop};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn pandoc_reads_our_tables() {
    let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s);
    let cell = |kind: &str, s: &str| Node::new(kind).child(text(s));
    let table = Node::new(node::TABLE)
        .child(
            Node::new(node::TABLE_ROW)
                .child(cell(node::TABLE_HEADER, "wide").prop(prop::COLSPAN, 2)),
        )
        .child(
            Node::new(node::TABLE_ROW)
                .child(cell(node::TABLE_CELL, "left"))
                .child(cell(node::TABLE_CELL, "right")),
        );
    let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(table));
    let json = rescribe_fmt_pandoc_json::emit(&doc).unwrap().value;

    let Ok(mut child) = Command::new("pandoc")
        .args(["-f", "json", "-t", "html"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    else {
        eprintln!("SKIP: pandoc not found");
        return;
    };
    child.stdin.take().unwrap().write_all(&json).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "pandoc rejected: {}",
        String::from_utf8_lossy(&json)
    );
    let html = String::from_utf8(out.stdout).unwrap();
    assert!(html.contains("colspan=\"2\""), "{html}");
    for word in ["wide", "left", "right"] {
        assert!(html.contains(word), "{html}");
    }
}
