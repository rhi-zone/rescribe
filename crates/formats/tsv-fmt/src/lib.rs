//! TSV (Tab-Separated Values) parser, AST, and emitter, following the IANA
//! registration of `text/tab-separated-values`.
//!
//! Three readers share one state machine: [`parse()`] builds a [`TsvDoc`],
//! [`events()`] iterates over an in-memory input, and [`StreamingParser`]
//! accepts chunks. [`emit()`] writes a [`TsvDoc`] and [`Writer`] writes events.
//!
//! The registration has no quoting or escaping: a `"` is an ordinary
//! character, and a field cannot contain a tab or line break. Text is UTF-8;
//! invalid bytes become U+FFFD.
//!
//! The optional `rescribe` feature (default off) adds
//! `crate::rescribe::{parse, emit}`, which translate [`TsvDoc`] to and from
//! rescribe's `Document` IR.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
#[cfg_attr(not(feature = "read"), allow(dead_code))]
mod scan;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{Cell, Diagnostic, LineEnding, Row, Severity, Span, TsvDoc};
#[cfg(feature = "reader-batch")]
pub use batch::StreamingParser;
#[cfg(feature = "writer-builder")]
pub use emit::emit;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
#[cfg(feature = "reader-ast")]
pub use parse::parse;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for TsvDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for TsvDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit_bytes(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for TsvDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for TsvDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for TsvDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(test, feature = "read", feature = "write"))]
mod tests {
    use super::*;

    const SAMPLES: &[&str] = &[
        "",
        "\n",
        "a\tb\n1\t2",
        "a\tb\r\n1\t\r\n",
        "a\rb\r",
        "\u{feff}a\tb\n",
        " a \t\"b\tc\"\n",
        "a\n\n\t\n",
        "h\u{e9}\t\u{1f600}\n",
    ];

    fn values(input: &str) -> Vec<Vec<String>> {
        let (doc, _) = parse(input);
        doc.rows
            .into_iter()
            .map(|r| r.cells.into_iter().map(|c| c.value).collect())
            .collect()
    }

    #[test]
    fn fields_are_verbatim() {
        assert_eq!(values("a\tb\n1\t2"), [["a", "b"], ["1", "2"]]);
        assert_eq!(values("\"x\ty\"\t z "), [["\"x", "y\"", " z "]]);
        assert_eq!(values("a\t\n"), [["a", ""]]);
        assert_eq!(values("\na"), [[""], ["a"]]);
    }

    #[test]
    fn uneven_rows_are_reported() {
        let (_, diagnostics) = parse("a\tb\n1\n");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].span, Span::new(4, 6));
    }

    #[test]
    fn samples_are_written_back_unchanged() {
        for input in SAMPLES {
            assert_eq!(emit(&parse(*input).0), *input);
        }
    }

    #[test]
    fn unrepresentable_characters_become_spaces() {
        let doc = TsvDoc {
            rows: vec![Row {
                cells: vec![Cell {
                    value: "a\tb\nc".into(),
                    ..Cell::default()
                }],
                ..Row::default()
            }],
            ..TsvDoc::default()
        };
        assert_eq!(emit(&doc), "a b c\n");
    }

    #[test]
    fn streaming_agrees_with_events_for_every_chunk_size() {
        for input in SAMPLES {
            let expected: Vec<OwnedEvent> = events(*input).map(Event::into_owned).collect();
            for size in 1..=input.len().max(1) {
                let mut actual = Vec::new();
                let mut parser = StreamingParser::new(|e: OwnedEvent| actual.push(e));
                for chunk in input.as_bytes().chunks(size) {
                    parser.feed(chunk);
                }
                parser.finish();
                assert_eq!(actual, expected, "{input:?} in chunks of {size}");
            }
        }
    }

    #[test]
    fn writer_agrees_with_emit() {
        for input in SAMPLES {
            let mut writer = Writer::new(Vec::new());
            for event in events(*input) {
                writer.write_event(event);
            }
            assert_eq!(writer.finish(), emit(&parse(*input).0).into_bytes());
        }
    }
}
