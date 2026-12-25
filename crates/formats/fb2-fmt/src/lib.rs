//! FictionBook 2 (FB2): readers, document tree and writers.
//!
//! ```
//! use fb2_fmt::{Emit, Events, FictionBook, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"<FictionBook><body><section><p>Hello</p></section></body></FictionBook>";
//!
//! // The whole tree.
//! let (book, diagnostics) = FictionBook::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(book.bodies().next().unwrap().text(), "Hello");
//! let bytes = book.emit();
//!
//! // Events pulled from memory, written as they come.
//! let mut writer = FictionBook::writer(Vec::new());
//! for event in FictionBook::events(input) {
//!     writer.write_event(event)?;
//! }
//! assert_eq!(writer.finish()?, bytes);
//!
//! // Events pushed to a handler from input that arrives in chunks.
//! let mut events = Vec::new();
//! let mut parser = FictionBook::streaming_parser(|event| events.push(event));
//! for chunk in input.chunks(7) {
//!     parser.feed(chunk);
//! }
//! parser.finish();
//! assert!(events.into_iter().eq(FictionBook::events(input)));
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # Limits
//!
//! - Input is read in the encoding its XML declaration names, if WHATWG's Encoding Standard has it;
//!   others are diagnosed.
//! - References to entities that the doctype declares as plain text are expanded, up to 16 MiB in
//!   total. Others stay in the text.
//! - Only [`Parse::parse`] diagnoses invalid base64 data in a `<binary>`.
//! - Text and elements outside the root element stay outside it, so the output has them there too.
//! - Comparing, cloning and debug-printing a tree recurse once per nesting level. Reading,
//!   writing and dropping one don't.
//!
//! The `rescribe` feature adds `rescribe::{parse, parse_bytes, emit}`, which translate to and from
//! rescribe's `Document`.

pub mod ast;
#[cfg(feature = "reader-batch")]
mod batch;
#[cfg(feature = "writer-builder")]
mod emit;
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
mod events;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch"
))]
mod machine;
mod metadata;
#[cfg(feature = "reader-ast")]
mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(any(feature = "writer-streaming", feature = "writer-builder"))]
pub mod writer;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-streaming",
    feature = "writer-builder"
))]
mod xml;

pub use ast::*;
#[cfg(feature = "reader-batch")]
pub use batch::StreamingParser;
#[cfg(feature = "writer-builder")]
pub use emit::fragment_to_xml;
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Event, OwnedEvent, TreeEvents};
pub use metadata::{Author, Date, PublishInfo, Series};
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[cfg(any(feature = "writer-streaming", feature = "writer-builder"))]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for FictionBook {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

/// Writes any tree: what XML can't represent, and [`Writer`] rejects, is replaced.
#[cfg(feature = "writer-builder")]
impl Emit for FictionBook {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for FictionBook {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for FictionBook {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for FictionBook {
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
mod tests;
