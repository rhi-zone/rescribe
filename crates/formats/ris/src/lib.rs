//! RIS (Research Information Systems) citation format parser, AST, and emitter.
//!
//! Three readers share one state machine: [`parse()`] builds a [`RisDoc`],
//! [`events()`] iterates over an in-memory input, and [`StreamingParser`]
//! accepts chunks. [`emit()`] writes a [`RisDoc`] and [`Writer`] writes events.
//!
//! A tag must start its line, as the format specification requires; an
//! indented one is ordinary text. Blank lines between fields and entries, and
//! a missing space after the hyphen of an empty field, are not preserved. Text
//! is UTF-8; invalid bytes become U+FFFD.
//!
//! The optional `rescribe` feature (default off) adds
//! `crate::rescribe::{parse, emit}`, which translate [`RisDoc`] to and from
//! rescribe's `Document` IR.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
mod mapping;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod scan;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::*;
#[cfg(feature = "reader-batch")]
pub use batch::StreamingParser;
#[cfg(feature = "writer-builder")]
pub use emit::emit;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
pub use mapping::*;
#[cfg(feature = "reader-ast")]
pub use parse::parse;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for RisDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for RisDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit_bytes(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for RisDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for RisDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for RisDoc {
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
        "\n\n",
        "TY  - JOUR\nAU  - Smith, John\nKW  - a\nAU  - Doe, Jane\nER  - \n",
        "TY  - BOOK\r\nTI  - T\r\nAB  - one\r\ntwo\r\n\r\nthree\r\n\r\nER  -\r\n",
        "\u{feff}TY  - JOUR\rTI  -\rER  - \r",
        "Provider: X\n\nTY  - JOUR\nuntagged\nTI  - T\nTY  - BOOK\nER  - extra\nAU  - lost\n",
        "TY  - \nTI  -  spaced \n TI  - indented\nTI  -x\n",
    ];

    fn stripped(input: &str) -> RisDoc {
        parse(input).0.strip_spans()
    }

    #[test]
    fn fields_keep_their_order() {
        let doc = stripped(SAMPLES[2]);
        let entry = &doc.entries[0];
        assert_eq!(entry.entry_type, "JOUR");
        let tags: Vec<_> = entry.fields.iter().map(|f| f.tag.as_str()).collect();
        assert_eq!(tags, ["AU", "KW", "AU"]);
        assert_eq!(entry.get_all("AU"), ["Smith, John", "Doe, Jane"]);
    }

    #[test]
    fn untagged_lines_continue_a_field() {
        let doc = stripped(SAMPLES[3]);
        assert_eq!(doc.line_ending, LineEnding::CrLf);
        assert_eq!(doc.entries[0].get_first("AB"), Some("one\ntwo\n\nthree"));
    }

    #[test]
    fn text_outside_entries_is_kept() {
        let (doc, diagnostics) = parse(SAMPLES[5]);
        assert_eq!(doc.entries.len(), 2);
        assert_eq!(doc.entries[0].leading[0].text, "Provider: X");
        assert_eq!(doc.entries[0].fields[0].tag, "");
        assert_eq!(doc.entries[0].fields[0].value, "untagged");
        let trailing: Vec<_> = doc.trailing.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(trailing, ["ER  - extra", "AU  - lost"]);
        let codes: Vec<_> = diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes.iter().filter(|c| **c == "ris::stray-line").count(), 3);
        assert!(codes.contains(&"ris::missing-er"));
    }

    #[test]
    fn spans_cover_tags_and_continuations() {
        let (doc, _) = parse("TY  - JOUR\nAB  - x\ny\n\nER  - \n");
        assert_eq!(doc.entries[0].fields[0].span, Span::new(11, 20));
        assert_eq!(doc.entries[0].span, Span::new(0, 28));
    }

    #[test]
    fn samples_round_trip() {
        for input in SAMPLES {
            let doc = stripped(input);
            assert_eq!(stripped(&emit(&doc)), doc, "{input:?}");
        }
    }

    #[test]
    fn a_continuation_line_cannot_become_a_tag() {
        let mut entry = RisEntry::new("JOUR");
        entry.add_field("AB", "a\nER  - b");
        let doc = RisDoc {
            entries: vec![entry],
            ..RisDoc::default()
        };
        assert_eq!(emit(&doc), "TY  - JOUR\nAB  - a\n ER  - b\nER  - \n\n");
    }

    #[test]
    fn cite_key_uses_author_and_year() {
        let mut entry = RisEntry::new("JOUR");
        entry.add_field("AU", "Smith, John");
        entry.add_field("PY", "2020/03");
        assert_eq!(entry.generate_cite_key(), "smith2020");
    }

    #[test]
    fn cite_key_prefers_the_id() {
        let mut entry = RisEntry::new("JOUR");
        entry.add_field("A1", "Doe, Jane");
        assert_eq!(entry.generate_cite_key(), "doe");
        entry.add_field("ID", "k1");
        assert_eq!(entry.generate_cite_key(), "k1");
    }

    #[test]
    fn normalized_and_suspicious_input_is_reported() {
        for (input, code, span) in [
            (
                "TY  - JOUR\n\nTI  - T\nER  - \n",
                "ris::blank-line",
                (11, 12),
            ),
            (
                "TY  - JOUR\r\nTI  - T\nER  - \n",
                "ris::mixed-line-endings",
                (0, 27),
            ),
            (
                "TY  - JOUR\nTI  - T\nAU - Smith\nER  - \n",
                "ris::malformed-tag",
                (19, 29),
            ),
        ] {
            let (_, diagnostics) = parse(input);
            assert_eq!(diagnostics.len(), 1, "{input:?}");
            assert_eq!(diagnostics[0].code, code);
            assert_eq!(diagnostics[0].span, Span::new(span.0, span.1));
        }
        let (_, diagnostics) = parse("TY  - JOUR\nAB  - one\n\ntwo\nCO-author\nER  - \n");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn invalid_tags_become_notes() {
        let mut entry = RisEntry::new("JOUR");
        entry.add_field("ER", "x");
        entry.add_field("DOI", "10.1/a");
        let doc = RisDoc {
            entries: vec![entry],
            ..RisDoc::default()
        };
        assert_eq!(
            emit(&doc),
            "TY  - JOUR\nN1  - ER: x\nN1  - DOI: 10.1/a\nER  - \n\n"
        );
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
