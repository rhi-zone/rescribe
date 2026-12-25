//! Whole-document parsing into the AST.

use crate::ast::{Diagnostic, DjotDoc, Severity, Span};
use crate::block::BlockParser;
use crate::inline::{Segment, Source};
use crate::sink::TreeSink;

/// Parse a Djot document.
///
/// Every input is a valid document; diagnostics point out constructs that
/// look unfinished or have no effect.
pub fn parse_str(input: &str) -> (DjotDoc, Vec<Diagnostic>) {
    let src = Source {
        text: input,
        base: 0,
    };
    let mut parser = BlockParser::default();
    let mut sink = TreeSink::default();
    let mut pos = 0;
    while let Some(line) = next_line(input, pos) {
        parser.line(src, line, &mut sink);
        pos = line.next;
    }
    parser.finish(src, &mut sink);
    sink.finish()
}

/// Parse bytes, replacing invalid UTF-8 with U+FFFD. Spans then refer to the
/// decoded text.
pub(crate) fn parse(input: &[u8]) -> (DjotDoc, Vec<Diagnostic>) {
    let text = String::from_utf8_lossy(input);
    let (doc, mut diagnostics) = parse_str(&text);
    if let Err(error) = std::str::from_utf8(input) {
        let start = error.valid_up_to();
        diagnostics.insert(
            0,
            Diagnostic::new(Severity::Warning, "input is not valid UTF-8")
                .with_span(Span::new(start, start + '\u{fffd}'.len_utf8()))
                .with_code("djot::invalid-utf8"),
        );
    }
    (doc, diagnostics)
}

/// The line starting at `start`, ended by LF, CRLF, CR or the end of `text`.
pub(crate) fn next_line(text: &str, start: usize) -> Option<Segment> {
    let rest = &text.as_bytes()[start..];
    if rest.is_empty() {
        return None;
    }
    let len = rest
        .iter()
        .position(|b| matches!(b, b'\n' | b'\r'))
        .unwrap_or(rest.len());
    let ending = match &rest[len..] {
        [] => 0,
        [b'\r', b'\n', ..] => 2,
        _ => 1,
    };
    Some(Segment {
        start,
        end: start + len,
        next: start + len + ending,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn blocks(input: &str) -> Vec<Block> {
        parse_str(input).0.strip_spans().blocks
    }

    fn text(content: &str) -> Inline {
        Inline::Text {
            content: content.into(),
            span: Span::NONE,
        }
    }

    fn para(content: &str) -> Block {
        Block::Paragraph {
            inlines: vec![text(content)],
            attr: Attr::default(),
            span: Span::NONE,
        }
    }

    #[test]
    fn heading_runs_to_the_blank_line() {
        let parsed = blocks("# a\n# b\n- c\n\nd");
        assert_eq!(parsed.len(), 2);
        let Block::Heading { inlines, .. } = &parsed[0] else {
            panic!("{parsed:?}");
        };
        assert_eq!(inlines.len(), 5);
    }

    #[test]
    fn blank_line_between_items_loosens() {
        for (input, expected) in [
            ("- a\n- b", true),
            ("- a\n\n- b", false),
            ("- a\n\n  - b\n- c", true),
            ("- a\n\n  b", false),
            ("- a\n- b\n\n", true),
        ] {
            let parsed = blocks(input);
            let Block::List { tight, .. } = parsed[0] else {
                panic!("{parsed:?}");
            };
            assert_eq!(tight, expected, "{input:?}");
        }
    }

    #[test]
    fn ambiguous_list_is_alphabetical_if_that_continues_it() {
        let parsed = blocks("i. a\nj. b");
        assert!(matches!(
            &parsed[..],
            [Block::List {
                kind: ListKind::Ordered {
                    style: OrderedStyle::LowerAlpha,
                    start: 9,
                    ..
                },
                items,
                ..
            }] if items.len() == 2
        ));
    }

    #[test]
    fn term_is_the_first_paragraph_of_a_definition_item() {
        let parsed = blocks(": term\n\n  def\n: other");
        let [Block::DefinitionList { items, .. }] = &parsed[..] else {
            panic!("{parsed:?}");
        };
        assert_eq!(items[0].term, vec![text("term")]);
        assert_eq!(items[0].definitions, vec![para("def")]);
        assert_eq!(items[1].term, vec![text("other")]);
    }

    #[test]
    fn div_fence_inside_code_is_code() {
        let parsed = blocks("::: a\n```\n:::\n```\n:::\nb");
        assert!(matches!(
            &parsed[..],
            [Block::Div { blocks, .. }, Block::Paragraph { .. }]
                if matches!(&blocks[..], [Block::CodeBlock { content, .. }] if content == ":::\n")
        ));
    }

    #[test]
    fn deep_nesting_is_bounded() {
        for input in [
            "> ".repeat(100_000),
            "[".repeat(100_000),
            "- ".repeat(9_999) + "a",
        ] {
            let (doc, _) = parse_str(&input);
            assert_eq!(doc.clone(), doc);
        }
        let (_, diagnostics) = parse_str(&("{_".repeat(1000) + "a" + &"_}".repeat(1000)));
        assert!(diagnostics.iter().any(|d| d.code == "djot::nesting-limit"));
    }

    #[test]
    fn spans_cover_attributes_and_delimiters() {
        let input = "{.x}\n*a*{.b} c\n";
        let (doc, _) = parse_str(input);
        let Block::Paragraph { inlines, span, .. } = &doc.blocks[0] else {
            panic!("{doc:?}");
        };
        assert_eq!(&input[span.start..span.end], "{.x}\n*a*{.b} c");
        let Inline::Strong { span, .. } = &inlines[0] else {
            panic!("{inlines:?}");
        };
        assert_eq!(&input[span.start..span.end], "*a*{.b}");
    }
}
