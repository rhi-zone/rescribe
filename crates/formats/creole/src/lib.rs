//! Creole wiki parser, AST, and writers.
//!
//! Covers [Creole 1.0](http://www.wikicreole.org/wiki/Creole1.0) including
//! placeholders, plus the [Creole Additions](http://www.wikicreole.org/wiki/CreoleAdditions):
//! definition lists, indented paragraphs, plug-ins, monospace, superscript,
//! subscript, underline and `[[description -> url]]`.
//!
//! The crate has no rescribe dependency by default. The `rescribe` feature
//! adds `rescribe::{parse, emit}`, which translate between [`CreoleDoc`] and
//! rescribe's `Document`.

pub mod ast;
pub mod events;

#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod inline;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod machine;

#[cfg(feature = "reader-ast")]
pub mod parse;

#[cfg(feature = "reader-batch")]
pub mod batch;

#[cfg(feature = "writer-builder")]
pub mod emit;

#[cfg(feature = "writer-streaming")]
pub mod writer;

#[cfg(feature = "rescribe")]
pub mod rescribe;

pub use ast::{
    Block, CreoleDoc, DefinitionDesc, DefinitionItem, DefinitionTerm, Diagnostic, Inline,
    LinkSyntax, ListItem, QuoteMarker, Severity, Span, TableCell, TableRow, collect_inline_text,
};
pub use events::{DocEvents, Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
#[cfg(feature = "reader-ast")]
pub use parse::{parse, parse_bytes};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};

#[cfg(feature = "reader-ast")]
impl Parse for CreoleDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse_bytes(input)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for CreoleDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for CreoleDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for CreoleDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for CreoleDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
