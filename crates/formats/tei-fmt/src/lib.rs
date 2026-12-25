//! Parser, AST and writer for TEI P5 (Text Encoding Initiative) documents, and for XML in
//! general: the tree and the events carry XML structure, not TEI meaning.
//!
//! ```
//! use tei_fmt::{Emit, Events, Parse, StreamingParse, StreamingWrite, TeiDoc};
//!
//! let input = b"<TEI><text><body><p>Hello</p></body></text></TEI>";
//!
//! // Read into a tree, and write the tree.
//! let (doc, diagnostics) = TeiDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // Pull events, and write them as they come.
//! let mut writer = TeiDoc::writer(Vec::new());
//! for event in TeiDoc::events(input) {
//!     writer.write_event(event)?;
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // Read input that arrives in chunks.
//! let mut count = 0;
//! let mut parser = TeiDoc::streaming_parser(|_event| count += 1);
//! for chunk in input.chunks(7) {
//!     parser.feed(chunk);
//! }
//! parser.finish();
//! assert_eq!(count, 9);
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! Parsing never fails: what isn't well-formed is kept as text and reported in a [`Diagnostic`].
//!
//! The `rescribe` feature (off by default) translates between [`TeiDoc`] and rescribe's
//! `Document`; that is where TEI's element names get their meaning.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-streaming"
))]
mod chars;
#[cfg(feature = "writer-builder")]
pub mod emit;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-streaming"
))]
mod encoding;
pub mod events;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod machine;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(test)]
mod tests;
mod tree;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod utf16;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{AttrPart, AttrValue, Diagnostic, Node, Severity, Span, TeiDoc, XmlDecl};
#[cfg(all(feature = "reader-batch", feature = "reader-ast"))]
pub use batch::BatchParser;
#[cfg(feature = "reader-batch")]
pub use batch::StreamingParser;
#[cfg(feature = "writer-builder")]
pub use emit::emit_fragment;
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Attrs, Event, OwnedEvent};
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for TeiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for TeiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for TeiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for TeiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for TeiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
