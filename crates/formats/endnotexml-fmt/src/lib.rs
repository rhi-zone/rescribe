//! Reads and writes the XML format in which EndNote exports references.
//!
//! [`EndNoteDoc`] is the AST and carries all five APIs from
//! `rescribe-format-api`:
//!
//! ```
//! use endnotexml_fmt::{EndNoteDoc, Emit, Events, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"<xml><records><record><titles><title>Hi</title></titles></record></records></xml>";
//!
//! let (doc, diagnostics) = EndNoteDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.records().next().unwrap().title().as_deref(), Some("Hi"));
//! let bytes = doc.emit();
//!
//! let mut writer = EndNoteDoc::writer(Vec::new());
//! for event in EndNoteDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), bytes);
//!
//! let mut count = 0;
//! let mut parser = EndNoteDoc::streaming_parser(|_event| count += 1);
//! for chunk in input.chunks(7) {
//!     parser.feed(chunk);
//! }
//! parser.finish();
//! assert_eq!(count, 11);
//! ```
//!
//! No reader fails: malformed markup is kept as text and reported as a
//! [`Diagnostic`].
//!
//! The input can be in UTF-8, UTF-16, or any encoding of the WHATWG Encoding
//! Standard that extends ASCII, as named in the XML declaration. Output is in the
//! declared encoding. Spans are offsets into the input's bytes in any case.
//!
//! References to entities that the document type declaration declares are
//! replaced with their text. Where that isn't possible, because an entity isn't
//! declared, is in another file, contains markup, or is excessively large, the
//! reference is kept as such: as [`Event::EntityRef`] in text, and as part of an
//! [`AttrValue`] in attributes.

// Each mode uses only a part of the shared modules.
#![cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
mod emit;
mod encoding;
pub mod events;
mod node;
mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod structure;
#[cfg(feature = "writer-streaming")]
pub mod writer;
mod xml;

pub use ast::{
    AttrValue, AuthorRole, Diagnostic, Element, EndNoteDoc, Leaf, LeafKind, OwnedAttrs, Record,
    Severity, Span, XmlDecl, XmlNode,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, Handler, StreamingParser};
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Event, OwnedEvent};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for EndNoteDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for EndNoteDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for EndNoteDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for EndNoteDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for EndNoteDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
