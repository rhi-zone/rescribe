//! Org-mode parser, AST, and writer.
//!
//! Follows the [Org Syntax](https://orgmode.org/worg/org-syntax.html)
//! document. There are three ways to read:
//!
//! - [`parse_str`] (or [`Parse::parse`](rescribe_format_api::Parse) for bytes)
//!   gives an [`OrgDoc`] tree with source spans;
//! - [`events()`] is an iterator that parses as it is advanced;
//! - [`StreamingParser`] takes the input in chunks and calls a handler.
//!
//! They run the same line-based state machine and agree on every input. What Org
//! decides from the whole document is applied to a tree afterwards, with
//! [`OrgDoc::resolve_radio_links`] and [`OrgDoc::resolve_todo_keywords`].
//!
//! To write, use [`Emit::emit`](rescribe_format_api::Emit) on a tree or feed
//! events to a [`Writer`]; the bytes are the same. Text is escaped where it needs
//! to be. `emit_with_diagnostics` also reports what Org cannot represent.
//!
//! Each of these has a Cargo feature, all on by default.
//!
//! The optional `rescribe` feature adds a `rescribe` module that translates
//! [`OrgDoc`] to and from rescribe's `Document`.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
// The readers and the writer each use a part of these.
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod block;
#[cfg_attr(not(feature = "read"), allow(dead_code))]
mod decode;
pub mod emit;
mod entities;
pub mod events;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod inline;
#[cfg(feature = "reader-ast")]
pub mod parse;
mod parts;
#[cfg(feature = "reader-ast")]
mod radio;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(feature = "writer-streaming")]
mod run;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod sink;
#[cfg(feature = "reader-ast")]
mod todo;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    AffiliatedKeyword, Block, CheckboxState, Diagnostic, Inline, LinkForm, ListItem, ListKind,
    MathDelimiter, OrgDoc, Severity, Span, TableCell, TableRow, is_document_keyword,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, StreamingParser};
pub use emit::AstEvents;
pub use entities::entity_text;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use parts::{CitationParts, CitationReference, TimestampParts};
pub use rescribe_format_api::Handler;
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for OrgDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl rescribe_format_api::Emit for OrgDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self).0
    }
}

#[cfg(feature = "reader-streaming")]
impl rescribe_format_api::Events for OrgDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    /// Invalid UTF-8 sequences become U+FFFD.
    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input)
    }
}

#[cfg(feature = "reader-batch")]
impl rescribe_format_api::StreamingParse for OrgDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl rescribe_format_api::StreamingWrite for OrgDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(test, feature = "read", feature = "write"))]
mod tests {
    use super::*;
    use rescribe_format_api::Emit as _;

    fn blocks(input: &str) -> Vec<Block> {
        parse_str(input).0.strip_spans().blocks
    }

    fn round_trip(input: &str) {
        let doc = parse_str(input).0;
        let written = String::from_utf8(doc.emit()).unwrap();
        assert_eq!(
            parse_str(&written).0.strip_spans(),
            doc.strip_spans(),
            "written as:\n{written}"
        );
    }

    fn text(s: &str) -> Inline {
        Inline::Text {
            text: s.into(),
            span: Span::NONE,
        }
    }

    fn paragraph(inlines: Vec<Inline>) -> Block {
        Block::Paragraph {
            inlines,
            span: Span::NONE,
        }
    }

    #[test]
    fn everything_round_trips() {
        for input in [
            "",
            "#+TITLE: t\n#+TODO: WAIT | GONE\n\n* WAIT [#A] COMMENT x /y/ [1/2]   :a:b:\nDEADLINE: <2024-01-01 Mon> CLOSED: [2024-01-02 Tue]\n:PROPERTIES:\n:K: v\n:E:\n:END:\ntext\n",
            "a\n  b \\\\\nc\n",
            "- a\n\n  b\n  - c\n    d\n- [X] e\n  #+begin_src sh -n :x y\n  ls\n\n    ,* z\n  #+end_src\n",
            "1. [@4] a\n2) b\n\n\n1. new\n",
            " * star\n * list\n",
            " - a\n * b\n   - c\n",
            "#+begin_quote\n * a\n#+end_quote\n",
            "<<<*a* b>>> [[u][see http://x.y *b*]] | <http://a\n  b> #+x\n",
            "| [1/2] | <l> |\n",
            "+--+\n+ x\n| y\n+--+\n\n#\ttab\n",
            "- /t/ :: d\n- u ::\n",
            "#+begin_quote\n- a\n#+end_quote\n",
            "#+begin_verse\n  a *b*\n\n c\n#+end_verse\n",
            "#+begin_example -n\n: x\n#+end_example\n#+begin_export latex\n\\x\n#+end_export\n#+begin_comment\n*no*\n#+end_comment\n",
            "# c\n#\n# d\n: f\n:\n:  g\n",
            "\\begin{align*}\nx\n\\end{align*}\n",
            "| a | b /c/ |\n|---+-|\n| \\vert{} |\n#+TBLFM: $1=2\n#+TBLFM: $2=3\n",
            "+---+\n| a |\n+---+\n",
            "#+NAME: n\n#+CAPTION[s]: long *c*\n#+ATTR_HTML: :w 1\n[[file:a.png]]\n",
            "#+NAME: orphan\n\ntext\n",
            "[fn:1] a\n\nb\n\n\nc\n[fn:2] d\n",
            "[fn:1] a\n#+NAME: x\n[fn:2] b\n",
            "- a\n    - b\n  - c\n",
            "#+CALL: f(x=1)\n",
            "#+BEGIN: never closed\n",
            "#+BEGIN: clocktable :x 1\nz\n#+END:\n:D:\nCLOCK: [2024-01-01 Mon 10:00]--[2024-01-01 Mon 11:00] =>  1:00\n:END:\n%%(diary)\n-----\n",
            "*a /b/* _u_ +s+ =v= ~c~ x^2 y_{a b} z_* [[u][d]] [[v]] <http://a b> https://a.b/c(d).\n",
            "[fn:1] [fn::x *y*] [fn:l:z] $a$ $$b$$ \\(c\\) \\[d\\] \\alpha{}x \\foo[a]{b} \\_  .\n",
            "x [2024-01-01]--[2024-01-02] <%%(f)> @@html:<b>@@ {{{m(a,b)}}} {{{n}}} [50%] <<t>> <<<r>>>\n",
            "[cite/t:see @k p. 3; @l] src_py[:x y]{1 {2}} call_f[a](b)[c]\n",
        ] {
            round_trip(input);
        }
    }

    #[test]
    fn unclosed_blocks_are_text() {
        let (doc, diagnostics) = parse_str(":DRAWER:\ntext\n* Heading\n:END:\n");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            doc.strip_spans().blocks[0],
            paragraph(vec![
                text(":DRAWER:"),
                Inline::SoftBreak { span: Span::NONE },
                text("text"),
            ])
        );
    }

    #[test]
    fn planning_is_the_one_line_below_the_heading() {
        let blocks = blocks("* H\nSCHEDULED: <2024-01-01 Mon>\nDEADLINE: <2024-01-02 Tue>\n");
        assert!(matches!(&blocks[1], Block::Planning { entries, .. } if entries.len() == 1));
        assert!(matches!(&blocks[2], Block::Paragraph { .. }));
    }

    #[test]
    fn emphasis_needs_its_borders() {
        for plain in [
            "a*b*",
            "* a *".trim_start_matches('*'),
            "2 * 3 * 4",
            "*a *b",
        ] {
            assert!(
                !matches!(&blocks(plain)[0], Block::Paragraph { inlines, .. }
                    if inlines.iter().any(|i| matches!(i, Inline::Bold(..)))),
                "{plain}"
            );
        }
    }

    #[test]
    fn literal_text_does_not_become_an_element() {
        let doc = OrgDoc {
            blocks: vec![paragraph(vec![
                text("- a"),
                Inline::SoftBreak { span: Span::NONE },
                text("# b"),
            ])],
        };
        let written = String::from_utf8(doc.emit()).unwrap();
        let blocks = parse_str(&written).0.blocks;
        assert!(
            matches!(&blocks[..], [Block::Paragraph { .. }]),
            "{written}"
        );
    }

    #[test]
    fn emit_escapes_text() {
        for sample in ["*x*", "a_b", "+ a", "| a", "2 *3* 4", "~a~ $x$ <<t>>"] {
            let doc = OrgDoc {
                blocks: vec![paragraph(vec![text(sample)])],
            };
            let (written, diagnostics) = doc.emit_with_diagnostics();
            assert!(diagnostics.is_empty(), "{sample}: {diagnostics:?}");
            let read = blocks(&String::from_utf8(written).unwrap());
            let [Block::Paragraph { inlines, .. }] = &read[..] else {
                panic!("{sample}: {read:?}");
            };
            let mut plain = String::new();
            for inline in inlines {
                match inline {
                    Inline::Text { text, .. } => plain.push_str(text),
                    Inline::Entity { name, .. } => plain.push_str(entity_text(name).unwrap()),
                    other => panic!("{sample}: {other:?}"),
                }
            }
            assert_eq!(plain, sample);
        }
    }

    #[test]
    fn what_cannot_be_written_is_reported() {
        let doc = OrgDoc {
            blocks: vec![paragraph(vec![Inline::Bold(Vec::new(), Span::NONE)])],
        };
        let (_, diagnostics) = doc.emit_with_diagnostics();
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    }

    #[test]
    fn table_rows_are_written_as_they_end() {
        let mut writer = Writer::new(Vec::new());
        let mut events = events("| a |\n| b |\n");
        for event in events.by_ref() {
            let ends_row = matches!(event, Event::EndTableRow);
            writer.write_event(event);
            if ends_row {
                break;
            }
        }
        // Nothing of the second row was given to the writer.
        assert_eq!(writer.finish(), b"| a |\n");
        assert!(events.next().is_some());
    }

    #[test]
    fn nesting_too_deep_is_reported() {
        let mut lists = String::new();
        for depth in 0..100 {
            lists.push_str(&format!("{}- x\n", " ".repeat(depth)));
        }
        let mut drawers = String::new();
        for depth in 0..100 {
            drawers.push_str(&format!("#+begin_a{depth}\n"));
        }
        for depth in (0..100).rev() {
            drawers.push_str(&format!("#+end_a{depth}\n"));
        }
        let footnotes = format!("x {}{}", "[fn:: ".repeat(100), "]".repeat(100));
        for input in [lists, drawers, footnotes] {
            let diagnostics = parse_str(&input).1;
            assert!(
                diagnostics.iter().any(|d| d.code == "org::nested-too-deep"),
                "{diagnostics:?}"
            );
        }
    }

    #[test]
    fn invalid_utf8_is_reported_by_events() {
        use rescribe_format_api::Events as _;
        let _ = OrgDoc::events(b"a\n");
        let mut events = EventIter::from_bytes(b"a \xff b\n");
        while events.next().is_some() {}
        assert_eq!(events.diagnostics().len(), 1);
    }

    #[test]
    fn spans_cover_the_whole_construct() {
        let input = "x *b*\n\n#+NAME: n\n#+begin_quote\nq\n#+end_quote\n\n- a\n  b\n- c\n";
        let doc = parse_str(input).0;
        let source: Vec<_> = doc
            .blocks
            .iter()
            .map(|b| &input[b.span().start..b.span().end])
            .collect();
        assert_eq!(
            source,
            [
                "x *b*",
                "#+NAME: n\n#+begin_quote\nq\n#+end_quote",
                "- a\n  b\n- c",
            ]
        );
        let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(inlines[1].span(), Span::new(2, 5));
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let mut input = String::new();
        for depth in 0..1000 {
            input.push_str(&" ".repeat(depth));
            input.push_str("- x\n");
        }
        input.push_str(&"[fn:: ".repeat(50_000));
        input.push_str(&"]".repeat(50_000));
        let doc = parse_str(&input).0;
        assert!(!doc.emit().is_empty());
    }
}
