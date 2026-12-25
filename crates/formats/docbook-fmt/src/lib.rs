//! DocBook (and generic XML) parser, AST, and emitter.
//!
//! The crate knows XML structure. What the element names mean is only known to
//! the optional `rescribe` feature (default off), whose
//! `rescribe::{parse, emit}` translate between this crate's AST and rescribe's
//! `Document`.
//!
//! `DocBookDoc` implements the shared `rescribe-format-api` traits:
//!
//! ```
//! use docbook_fmt::{DocBookDoc, Emit, Events, OwnedEvent, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"<article><para>Hello</para></article>";
//!
//! // The whole tree.
//! let (doc, diagnostics) = DocBookDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // Events pulled from input in memory, written one at a time.
//! let mut writer = DocBookDoc::writer(Vec::new());
//! for event in DocBookDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // Events pushed as chunks of input arrive.
//! let mut count = 0;
//! let mut parser = DocBookDoc::streaming_parser(|_: OwnedEvent| count += 1);
//! parser.feed(&input[..10]);
//! parser.feed(&input[10..]);
//! parser.finish();
//! assert_eq!(count, 5);
//! ```
//!
//! The readers accept any input. Markup that isn't well-formed is kept as text
//! and reported as a [`Diagnostic`]. Input is UTF-8 unless it begins like
//! UTF-16 or the XML declaration names a single-byte encoding. Input that is
//! already a string goes to [`parse_str`].

pub mod ast;
pub mod batch;
mod chars;
mod charset;
pub mod emit;
mod entities;
pub mod events;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod scan;
mod sink;
mod utf16;
pub mod writer;

pub use ast::{AttrStyle, Attribute, Diagnostic, DocBookDoc, Node, Severity, Span, XmlDecl};
pub use batch::{BatchParser, StreamingParser};
pub use emit::{emit_checked, emit_fragment};
pub use events::{Event, EventIter, OwnedEvent};
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

impl Parse for DocBookDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl Emit for DocBookDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl Events for DocBookDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl StreamingParse for DocBookDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for DocBookDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod smoke {
    use super::*;

    #[test]
    fn smoke_parse_document() {
        let input =
            br#"<?xml version="1.0"?><article><title>Hi</title><para>Body</para></article>"#;
        let (doc, diags) = DocBookDoc::parse(input);
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(doc.root().is_some());
    }

    #[test]
    fn smoke_roundtrip() {
        let input =
            br#"<?xml version="1.0"?><article><title>Hi</title><para>A &amp; B</para></article>"#;
        let (doc1, _) = DocBookDoc::parse(input);
        let emitted = doc1.emit();
        let (doc2, diags) = DocBookDoc::parse(&emitted);
        assert!(diags.is_empty());
        assert_eq!(doc1.strip_spans(), doc2.strip_spans(), "roundtrip mismatch");
    }

    #[test]
    fn smoke_events() {
        let input = b"<para>Hello <emphasis>world</emphasis></para>";
        let evts: Vec<_> = DocBookDoc::events(input).collect();
        assert!(!evts.is_empty());
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { name, .. } if name == "para"))
        );
    }

    #[test]
    fn smoke_event_roundtrip() {
        let input =
            br#"<?xml version="1.0"?><article><title>Hi</title><para>Body</para></article>"#;
        let (doc1, _) = DocBookDoc::parse(input);
        let evts = events::events_from_doc(&doc1);
        let doc2 = events::collect_doc(evts);
        assert_eq!(
            doc1.strip_spans(),
            doc2.strip_spans(),
            "event roundtrip mismatch"
        );
    }

    #[test]
    fn smoke_batch_parser() {
        let mut p = BatchParser::new();
        p.feed(b"<article><title>Hello</title>");
        p.feed(b"<para>World</para></article>");
        let (doc, diags) = p.finish();
        assert!(diags.is_empty());
        assert!(doc.root().is_some());
    }

    #[test]
    fn smoke_streaming_parser() {
        let mut evts = Vec::new();
        let mut p = StreamingParser::new(|ev| evts.push(ev));
        p.feed(b"<article><title>Hello</title>");
        p.feed(b"<para>World</para></article>");
        let diags = p.finish();
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { name, .. } if name == "title"))
        );
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::Text(t) if t == "World"))
        );
    }

    #[test]
    fn smoke_streaming_parser_splits_text_across_chunks() {
        // "Hello, world" split mid-word across two feed() calls must arrive
        // as one Text event, not two.
        let mut evts = Vec::new();
        let mut p = StreamingParser::new(|ev| evts.push(ev));
        p.feed(b"<para>Hello, wo");
        p.feed(b"rld</para>");
        let diags = p.finish();
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        let texts: Vec<_> = evts
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["Hello, world"]);
    }

    #[test]
    fn smoke_streaming_parser_splits_tag_across_chunks() {
        let mut evts = Vec::new();
        let mut p = StreamingParser::new(|ev| evts.push(ev));
        p.feed(b"<emph");
        p.feed(b"asis>hi</emphasis>");
        let diags = p.finish();
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { name, .. } if name == "emphasis"))
        );
    }

    #[test]
    fn smoke_writer() {
        use std::borrow::Cow;

        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::StartElement {
            name: Cow::Borrowed("para"),
            attrs: vec![],
        });
        w.write_event(Event::Text(Cow::Borrowed("Hello")));
        w.write_event(Event::EndElement {
            name: Cow::Borrowed("para"),
        });
        let bytes = w.finish();
        assert_eq!(String::from_utf8(bytes).unwrap(), "<para>Hello</para>");
    }

    #[test]
    fn smoke_escape() {
        let input = b"<para>&amp; &lt; &gt;</para>";
        let (doc, _) = DocBookDoc::parse(input);
        let emitted = doc.emit();
        let xml = String::from_utf8(emitted).unwrap();
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;"));
        assert!(xml.contains("&gt;"));
    }

    #[test]
    fn smoke_self_closing() {
        let input = b"<para>Hello<sbr/>World</para>";
        let (doc, _) = DocBookDoc::parse(input);
        let emitted = doc.emit();
        let xml = String::from_utf8(emitted).unwrap();
        assert!(xml.contains("<sbr/>"));
    }
}
