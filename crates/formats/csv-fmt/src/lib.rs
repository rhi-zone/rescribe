//! CSV (Comma-Separated Values) parser, AST, and emitter, following RFC 4180.
//!
//! Three readers share one state machine: [`parse()`] builds a [`CsvDoc`],
//! [`events()`] iterates over an in-memory input, and [`StreamingParser`]
//! accepts chunks. [`emit()`] writes a [`CsvDoc`] and [`Writer`] writes events.
//!
//! Spaces are part of a field, blank lines are rows without cells, and input
//! RFC 4180 does not allow is kept as text with a [`Diagnostic`]. Text is
//! UTF-8; invalid bytes become U+FFFD.
//!
//! The optional `rescribe` feature (default off) adds
//! `crate::rescribe`, which translate [`CsvDoc`] to and from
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

pub use ast::{Cell, CsvDoc, Delimiter, Diagnostic, LineEnding, Row, Severity, Span};
#[cfg(feature = "reader-batch")]
pub use batch::StreamingParser;
#[cfg(feature = "writer-builder")]
pub use emit::emit;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events, events_with_delimiter};
#[cfg(feature = "reader-ast")]
pub use parse::{parse, parse_with_delimiter};
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for CsvDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for CsvDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit_bytes(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for CsvDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for CsvDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for CsvDoc {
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
        "a,b,c\n1,2,3",
        "a,b\r\n1,\r\n",
        "a\rb\r",
        "\u{feff}a,b\n",
        " a , \"b\" \n",
        "\"x\ny\",\"say \"\"hi\"\"\"\n",
        "\"q\"r\"s,t\n",
        "\"open,\nrest\n",
        "a\n\n\"\"\n,\n",
        "a;b\n1;2\n",
        "\"\"",
        "\"\"\"",
        "h\u{e9},\u{1f600}\n",
    ];

    fn values(input: &str) -> Vec<Vec<String>> {
        let (doc, _) = parse(input);
        doc.rows
            .into_iter()
            .map(|r| r.cells.into_iter().map(|c| c.value).collect())
            .collect()
    }

    fn cell(value: &str) -> Cell {
        Cell {
            value: value.into(),
            ..Cell::default()
        }
    }

    #[test]
    fn fields_follow_rfc_4180() {
        assert_eq!(values("a,b\n1,2"), [["a", "b"], ["1", "2"]]);
        assert_eq!(values("\"x,\ny\",z"), [["x,\ny", "z"]]);
        assert_eq!(values("\"say \"\"hi\"\"\""), [["say \"hi\""]]);
        assert_eq!(values(" a , b"), [[" a ", " b"]]);
        assert_eq!(values("a,"), [["a", ""]]);
    }

    #[test]
    fn malformed_quotes_are_kept_with_a_diagnostic() {
        for (input, value, code) in [
            ("\"q\"r", "qr", "csv::text-after-quote"),
            ("\"open\nx", "open\nx", "csv::unclosed-quote"),
            ("a\"b", "a\"b", "csv::stray-quote"),
        ] {
            let (doc, diagnostics) = parse(input);
            assert_eq!(doc.rows[0].cells[0].value, value);
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].code, code);
        }
    }

    #[test]
    fn a_field_can_have_two_problems() {
        let (_, diagnostics) = parse(b"\"open \xff");
        let codes: Vec<_> = diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["csv::unclosed-quote", "csv::invalid-utf8"]);
    }

    #[test]
    fn uneven_rows_are_reported() {
        let (_, diagnostics) = parse("a,b\n\n1\n");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "csv::field-count");
        assert_eq!(diagnostics[0].span, Span::new(5, 7));
    }

    #[test]
    fn spans_cover_quotes_and_line_endings() {
        let (doc, _) = parse("\"a\",b\r\nc");
        assert_eq!(doc.rows[0].span, Span::new(0, 7));
        assert_eq!(doc.rows[0].cells[0].span, Span::new(0, 3));
        assert_eq!(doc.rows[1].span, Span::new(7, 8));
    }

    #[test]
    fn well_formed_input_is_written_back_unchanged() {
        for input in [
            "a,b\r\n1,\r\n",
            "\u{feff}a,\"b\"",
            "a\n\n\"\"\n,\n",
            " a , \"b\" \n",
        ] {
            assert_eq!(emit(&parse(input).0), input);
        }
    }

    #[test]
    fn samples_round_trip() {
        for input in SAMPLES {
            let doc = parse(*input).0.strip_spans();
            assert_eq!(parse(&emit(&doc)).0.strip_spans(), doc, "{input:?}");
        }
    }

    #[test]
    fn writer_quotes_what_would_not_survive_bare() {
        let doc = CsvDoc {
            rows: vec![Row {
                cells: vec![cell("a,b"), cell("\""), cell("x\ny")],
                ..Row::default()
            }],
            ..CsvDoc::default()
        };
        assert_eq!(emit(&doc), "\"a,b\",\"\"\"\",\"x\ny\"\n");
    }

    #[test]
    fn other_delimiters_are_preserved() {
        let input = "a;\"b;c\"\n1,5;2\n";
        let (doc, _) = parse_with_delimiter(input, Delimiter::SEMICOLON);
        assert_eq!(doc.rows[0].cells[1].value, "b;c");
        assert_eq!(doc.rows[1].cells[0].value, "1,5");
        assert_eq!(emit(&doc), input);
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
