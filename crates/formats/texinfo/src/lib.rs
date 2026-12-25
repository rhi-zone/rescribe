//! Texinfo parser, AST, and writer.
//!
//! - [`parse()`] builds the whole [`TexinfoDoc`];
//! - [`events()`] iterates over events of input in memory;
//! - [`StreamingParser`] takes input in chunks and calls a [`Handler`] per event;
//! - [`emit()`] writes a [`TexinfoDoc`], and [`Writer`] writes events.
//!
//! Macros are not expanded, `@include` files are not read, and conditionals are not evaluated:
//! all are kept as they stand.
//!
//! The `rescribe` feature adds a `rescribe` module that translates to and from rescribe's
//! `Document`.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
mod builder;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg(feature = "reader-ast")]
pub mod parse;
pub mod raw;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
mod walk;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Accent, ArgCommand, Block, Conditional, DefinitionItem, DefinitionTerm, Diagnostic,
    Environment, HeadingKind, Inline, ListItem, NoteCommand, RawCommand, RawInlineCommand,
    Severity, Span, Style, SymbolKind, TableCell, TableCommand, TableRow, TexinfoDoc,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, Handler, StreamingParser};
#[cfg(feature = "writer-builder")]
pub use emit::emit;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
#[cfg(feature = "reader-ast")]
pub use parse::{parse, parse_bytes};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for TexinfoDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for TexinfoDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self).into_bytes()
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for TexinfoDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for TexinfoDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for TexinfoDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
