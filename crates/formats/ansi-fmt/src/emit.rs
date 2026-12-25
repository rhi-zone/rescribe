//! ANSI emitter — converts an [`AnsiDoc`] to bytes.

use crate::ast::{AnsiDoc, AnsiNode};
use crate::writer::Writer;

/// Emit an [`AnsiDoc`] through the streaming [`Writer`].
pub(crate) fn emit(doc: &AnsiDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    for node in &doc.nodes {
        writer.write_event(node.as_event());
    }
    writer.finish()
}

/// The document's text and line endings, without any control function.
pub fn collect_text(doc: &AnsiDoc) -> String {
    let mut out = String::new();
    for node in &doc.nodes {
        match node {
            AnsiNode::Text { text, .. } => out.push_str(text),
            AnsiNode::Newline { ending, .. } => out.push_str(ending.as_str()),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Span;
    use crate::parse::parse;
    use crate::style::Style;

    #[test]
    fn verbatim_forms_survive() {
        for input in [
            &b"\x1b[01;34mdir\x1b[0m\r\n"[..],
            b"\x1b[1mleft open",
            b"\x1b[m\x1b[0m\x1b[0;1mx",
            b"\x1b7\x1b[1m\x1b8x\x1b[s\x1b[u",
            b"\x1b[2;3f\x1b[2;3H\x1b[4r\x1b[4;9r\x1b[3J",
            b"\x1b]8;id=a;http://x\x1b\\t\x1b]8;;\x07",
            b"\x1b[12\nab\x1b\x1b[\xff\x1bPq#0\x1b\\\x07\x7f",
        ] {
            let (doc, _) = parse(input);
            assert_eq!(emit(&doc), input);
        }
    }

    #[test]
    fn text_brings_its_own_style() {
        let text = |text: &str, bold| AnsiNode::Text {
            text: text.into(),
            style: Style {
                bold,
                ..Style::default()
            },
            span: Span::NONE,
        };
        let doc = AnsiDoc {
            nodes: vec![text("a", true), text("b", false), text("c", true)],
            span: Span::NONE,
        };
        assert_eq!(emit(&doc), b"\x1b[1ma\x1b[0mb\x1b[1mc\x1b[0m");
    }
}
