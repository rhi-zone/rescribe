//! reStructuredText parser and writer.
//!
//! | | whole document | incremental |
//! |---|---|---|
//! | read | [`parse`] | [`events`], [`StreamingParser`] |
//! | write | [`emit`] | [`Writer`] |
//!
//! Parsing never fails: malformed markup is kept as text, and reported as a
//! [`Diagnostic`] by [`parse_with_diagnostics`], [`EventIter::diagnostics`] and
//! [`StreamingParser::finish`].
//!
//! Parsing does not resolve references, because a definition may come after its
//! uses. [`Targets`] resolves them for a whole document.
//!
//! What a block quote, or the body of a definition, field or directive, contains
//! depends on its least indented line, so the incremental readers may have to see
//! all of it before they report its first event.
//!
//! The optional `rescribe` feature translates to and from rescribe's `Document`.

pub mod ast;
pub mod batch;
mod block;
pub mod directives;
pub mod events;
mod inline;
mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
mod table;
pub mod targets;
pub mod writer;

pub use ast::*;
pub use batch::{BatchParser, StreamingParser};
pub use events::{Event, EventIter, EventKind, OwnedEvent, Tag, TagEnd, events};
pub use parse::parse_with_diagnostics;
pub use rescribe_format_api::{
    Diagnostic, Emit, Events, Handler, Parse, Severity, Span, StreamingParse, StreamingWrite,
};
pub use targets::Targets;
pub use writer::{Writer, emit};

use std::convert::Infallible;

/// Parse a document into a tree that borrows from `input`.
pub fn parse(input: &str) -> Result<RstDoc<'_>, Infallible> {
    Ok(parse_with_diagnostics(input).0)
}

impl Parse for RstDoc<'static> {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

impl Emit for RstDoc<'_> {
    fn emit(&self) -> Vec<u8> {
        writer::emit(self)
    }
}

impl Events for RstDoc<'static> {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl StreamingParse for RstDoc<'static> {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for RstDoc<'static> {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLES: &[&str] = &[
        "Title\n=====\n\nText *em* **strong** ``code`` `a <http://b>`_ c_.\n\n.. _c: http://d\n",
        "- a\n\n  - b\n\n    para\n- c\n\n1. x\n2. y\n",
        "Term : class\n    Body::\n\n        code\n\n:Field: value\n    more\n",
        ".. note:: Text\n   more\n\n   - item\n\n.. code:: rust\n   :name: n\n\n   fn main() {}\n",
        "+---+---+\n| a | b |\n+===+===+\n| c     |\n+---+---+\n",
        "=====  =====\nA      B\n=====  =====\n1      2\n=====  =====\n",
        "| a\n|   b\n    c\n|\n| d\n\nBefore\n\n    Quote\n\n    -- Me\n",
        ".. [1] Note\n.. |s| replace:: *x*\n.. comment\n\n-v, --verbose  Text\n\n>>> 1\n1\n",
        "Un*closed ``and `open\n\n.. _broken\n\n+---+\n| x\n",
        "Top\n\n        second\n\n    first\n\n    -- By\n\n    next\n",
        "Term\n        deep\n\n    body\n\n:f:\n        deep\n\n    body\n",
        "* item\n\n      deep\n\n   less\n\n    -a  x\n    +b  y\n",
        ".. parsed-literal::\n   :class: c\n\n   a *b*\n     c |d|\n\n   e\n\n.. unknown:: a\n     b\n\n   x *-- y\n",
        ".. role:: py(code)\n\n:py:`\"\\n\"` and :sub:`x` is: y `t <u_>`__ `v <w_>`_\n",
    ];

    fn owned(input: &str) -> Vec<OwnedEvent> {
        events(input).map(Event::into_owned).collect()
    }

    fn tree(input: &str) -> Vec<Block<'_>> {
        let Ok(mut doc) = parse(input);
        doc.strip_spans();
        std::mem::take(&mut doc.blocks)
    }

    fn codes(input: &str) -> Vec<&'static str> {
        let (_, diagnostics) = parse_with_diagnostics(input);
        diagnostics.iter().map(|d| d.code).collect()
    }

    #[test]
    fn events_match_tree() {
        for s in SAMPLES {
            let Ok(doc) = parse(s);
            let mut walked = Vec::new();
            events::walk(
                &doc.blocks,
                &mut sink::EventSink {
                    emit: |e: Event<'_>| walked.push(e.into_owned().kind),
                    diagnostics: &mut Vec::new(),
                },
            );
            let kinds: Vec<_> = owned(s).into_iter().map(|e| e.kind).collect();
            assert_eq!(walked, kinds, "{s}");
        }
    }

    #[test]
    fn events_have_spans() {
        let s = "Some *text*\n";
        let spans: Vec<_> = events(s)
            .filter(|e| !matches!(e.kind, EventKind::Start(_)))
            .map(|e| &s[e.span.start..e.span.end])
            .collect();
        assert_eq!(spans, ["Some ", "text", "*text*", "Some *text*"]);
    }

    #[test]
    fn all_readers_report_the_same_problems() {
        for s in SAMPLES {
            let (_, expected) = parse_with_diagnostics(s);
            let mut iter = events(s);
            iter.by_ref().for_each(drop);
            assert_eq!(iter.diagnostics(), expected, "{s}");
            let mut parser = StreamingParser::new(|_: OwnedEvent| {});
            for chunk in s.as_bytes().chunks(3) {
                parser.feed(chunk);
            }
            assert_eq!(parser.finish(), expected, "{s}");
        }
    }

    #[test]
    fn least_indented_line_sets_the_indentation() {
        let nested = tree("Top\n\n        second\n\n    first\n");
        let Block::Blockquote { children, .. } = &nested[1] else {
            panic!("{nested:?}");
        };
        assert!(matches!(
            children.as_slice(),
            [Block::Blockquote { .. }, Block::Paragraph { .. }]
        ));
        assert!(codes("Top\n\n        second\n\n    first\n").is_empty());
    }

    #[test]
    fn skipped_title_levels_are_reported() {
        let s = "A\n===\n\nB\n---\n\nC\n~~~\n\nD\n===\n\nE\n~~~\n";
        assert_eq!(codes(s), ["rst::skipped-title-level"]);
    }

    #[test]
    fn embedded_alias_defines_its_text() {
        let Ok(doc) = parse("`Click <x_>`_ and Click_\n\n.. _x: http://a\n");
        let targets = Targets::new(&doc);
        assert_eq!(targets.resolve("click").as_deref(), Some("http://a"));
    }

    #[test]
    fn csv_dialects_round_trip() {
        let rows = vec![vec![" a\"b".to_string(), "c!,\nd".to_string()]];
        for (escape, delimiter) in [(None, ','), (Some('!'), ' '), (Some('\\'), '\t')] {
            let dialect = directives::CsvDialect {
                delimiter,
                escape,
                ..Default::default()
            };
            assert_eq!(dialect.read(&dialect.write(&rows)), rows);
        }
    }

    #[test]
    fn chunks_do_not_matter() {
        for s in SAMPLES {
            for size in [1, 2, 7] {
                let mut got = Vec::new();
                let mut p = StreamingParser::new(|e: OwnedEvent| got.push(e));
                for chunk in s.as_bytes().chunks(size) {
                    p.feed(chunk);
                }
                p.finish();
                assert_eq!(got, owned(s), "{s}");
            }
        }
    }

    #[test]
    fn output_reads_back() {
        for s in SAMPLES {
            let Ok(mut doc) = parse(s);
            let out = String::from_utf8(emit(&doc)).unwrap();
            let Ok(mut again) = parse(&out);
            doc.strip_spans();
            again.strip_spans();
            assert_eq!(doc, again, "{s}\n---\n{out}");
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let quotes: String = (0..3000).map(|i| " ".repeat(i) + "- x\n\n").collect();
        for input in ["- ".repeat(50_000), quotes] {
            let Ok(doc) = parse(&input);
            emit(&doc);
        }
    }
}
