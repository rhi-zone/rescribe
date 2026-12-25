//! JATS (Journal Article Tag Suite) and generic XML parser, AST, and emitter.
//!
//! The crate knows XML structure only: it has no DTD or schema, and accepts any document,
//! malformed ones included. What the JATS elements mean is the concern of the optional `rescribe`
//! feature, which translates between [`JatsDoc`] and rescribe's document model.
//!
//! ```
//! use jats_fmt::{Emit, Event, Events, JatsDoc, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"<p>Hello</p>";
//!
//! // The whole tree.
//! let (doc, diagnostics) = JatsDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // One event at a time, from input in memory.
//! let mut writer = JatsDoc::writer(Vec::new());
//! for event in JatsDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // One event at a time, from input that arrives in chunks.
//! let mut text = String::new();
//! let mut parser = JatsDoc::streaming_parser(|event: Event<'static>| {
//!     if let Event::Text(t) = event {
//!         text.push_str(&t);
//!     }
//! });
//! parser.feed(b"<p>Hel");
//! parser.feed(b"lo</p>");
//! parser.finish();
//! assert_eq!(text, "Hello");
//! ```
//!
//! XML that arrives in an encoding other than UTF-8, UTF-16, ISO-8859-1 or windows-1252 has to be
//! decoded by the caller; see [`parse_str`].

pub mod ast;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod attlist;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod encoding;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod entities;
pub mod events;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-streaming"
))]
mod names;
pub mod parse;
#[cfg(feature = "registry")]
pub mod registry;
#[cfg(feature = "registry-derive")]
pub mod registry_derive;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod scan;
#[cfg(feature = "writer-streaming")]
pub mod writer;

// ── Public re-exports ─────────────────────────────────────────────────────────

pub use ast::{AttrPart, AttrValue, Attribute, Diagnostic, JatsDoc, Node, Severity, Span, XmlDecl};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, StreamingParser};
#[cfg(feature = "writer-builder")]
pub use emit::emit_fragment;
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Attributes, Event, OwnedEvent, TreeEvents};
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for JatsDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for JatsDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for JatsDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for JatsDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for JatsDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(
    test,
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-builder"
))]
mod smoke {
    use super::*;

    #[test]
    fn smoke_parse_document() {
        let input = br#"<?xml version="1.0"?><article><title>Hi</title><p>Body</p></article>"#;
        let (doc, diags) = JatsDoc::parse(input);
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(doc.root().is_some());
    }

    #[test]
    fn smoke_roundtrip() {
        let input = br#"<?xml version="1.0"?><article><title>Hi</title><p>A &amp; B</p></article>"#;
        let (doc1, _) = JatsDoc::parse(input);
        let emitted = doc1.emit();
        let (doc2, diags) = JatsDoc::parse(&emitted);
        assert!(diags.is_empty());
        assert_eq!(doc1.strip_spans(), doc2.strip_spans(), "roundtrip mismatch");
    }

    #[test]
    fn smoke_events() {
        let input = b"<p>Hello <italic>world</italic></p>";
        let evts: Vec<_> = JatsDoc::events(input).collect();
        assert!(!evts.is_empty());
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { name, .. } if name == "p"))
        );
    }

    #[test]
    fn smoke_event_roundtrip() {
        let input = br#"<?xml version="1.0"?><article><title>Hi</title><p>Body</p></article>"#;
        let (doc1, _) = JatsDoc::parse(input);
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
        p.feed(b"<p>World</p></article>");
        let (doc, diags) = p.finish();
        assert!(diags.is_empty());
        assert!(doc.root().is_some());
    }

    #[test]
    fn smoke_streaming_parser() {
        let mut evts = Vec::new();
        let mut p = StreamingParser::new(|ev| evts.push(ev));
        p.feed(b"<article><title>Hello</title>");
        p.feed(b"<p>World</p></article>");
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
        let mut evts = Vec::new();
        let mut p = StreamingParser::new(|ev| evts.push(ev));
        p.feed(b"<p>Hello, wo");
        p.feed(b"rld</p>");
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
        p.feed(b"<ita");
        p.feed(b"lic>hi</italic>");
        let diags = p.finish();
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(
            evts.iter()
                .any(|e| matches!(e, Event::StartElement { name, .. } if name == "italic"))
        );
    }

    #[test]
    fn smoke_writer() {
        use std::borrow::Cow;

        let mut w = Writer::new(Vec::<u8>::new());
        w.write_event(Event::StartElement {
            name: Cow::Borrowed("p"),
            attrs: vec![],
        });
        w.write_event(Event::Text(Cow::Borrowed("Hello")));
        w.write_event(Event::EndElement {
            name: Cow::Borrowed("p"),
        });
        let bytes = w.finish();
        assert_eq!(String::from_utf8(bytes).unwrap(), "<p>Hello</p>");
    }

    #[test]
    fn smoke_escape() {
        let input = b"<p>&amp; &lt; &gt;</p>";
        let (doc, _) = JatsDoc::parse(input);
        let emitted = doc.emit();
        let xml = String::from_utf8(emitted).unwrap();
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;"));
        assert!(xml.contains("&gt;"));
    }

    #[test]
    fn smoke_self_closing() {
        let input = b"<p>Hello<break/>World</p>";
        let (doc, _) = JatsDoc::parse(input);
        let emitted = doc.emit();
        let xml = String::from_utf8(emitted).unwrap();
        assert!(xml.contains("<break/>"));
    }
}
