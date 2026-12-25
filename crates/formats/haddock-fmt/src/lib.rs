//! Parser and writer for Haddock, the documentation markup of Haskell.
//!
//! The grammar is that of the reference implementation, haddock-library 1.11.
//! Unreleased additions of 1.12, such as `@since pkg-1.2`, are plain text.
//! Input is the markup itself, without Haskell comment syntax.
//!
//! - [`parse`] returns a tree with source spans, and diagnostics.
//! - [`events`] iterates over a document in memory.
//! - [`StreamingParser`] takes chunks and reports events to a handler.
//! - [`build`] serializes a tree, [`Writer`] serializes events.
//!
//! The parser departs from haddock-library where that would lose text or
//! contradict its documentation:
//!
//! - Tables in which text is outside of the cells are kept as text.
//! - An escaped closing delimiter at the end of a paragraph doesn't close.
//! - The label of a link at the start of a paragraph can't contain blank lines.
//! - White space around the lines and text of a table cell is dropped.
//! - A list directly after a heading is an ordinary list. In haddock-library, an
//!   item after one with nested paragraphs would start another list there.
//!
//! The optional `rescribe` feature adds the translation to and from
//! rescribe's `Document`.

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
#[cfg(feature = "writer-streaming")]
pub mod writer;

#[cfg(feature = "writer-streaming")]
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
mod emitter;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
#[cfg_attr(not(feature = "reader-streaming"), allow(dead_code))]
mod expand;

// Shared by the readers and writers; which parts are used depends on the
// features.
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod block;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod inline;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod source;
#[cfg_attr(not(all(feature = "read", feature = "write")), allow(dead_code))]
mod table;

pub use ast::{
    Block, DefinitionItem, Diagnostic, HaddockDoc, ImageSyntax, Inline, LinkSyntax, ListItem,
    ListMarker, Severity, Span, TableCell, TableRow, collect_inline_text,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
#[cfg(feature = "writer-builder")]
pub use emit::{build, build_inlines};
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
#[cfg(feature = "reader-ast")]
pub use parse::{parse, parse_bytes, parse_inlines};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for HaddockDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for HaddockDoc {
    fn emit(&self) -> Vec<u8> {
        build(self).into_bytes()
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for HaddockDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(String::from_utf8_lossy(input))
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for HaddockDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for HaddockDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
