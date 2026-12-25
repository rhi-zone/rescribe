//! XWiki 2.1 parser, AST and writer.
//!
//! The syntax is what the reference implementation, `xwiki-rendering`, accepts
//! for `xwiki/2.1`. Where it discards source text, this crate keeps it and
//! reports a [`Diagnostic`].
//!
//! - [`parse()`] builds an [`XwikiDoc`].
//! - [`events()`] iterates over an in-memory document without building a tree.
//! - [`StreamingParser`] takes input in chunks and calls a handler.
//! - [`emit::build`] and [`emit::emit`] serialize an [`XwikiDoc`].
//! - [`Writer`] serializes events as they arrive.
//!
//! The content of a macro is up to that macro and stays source text. Pass it to
//! [`parse()`] for macros known to contain wiki syntax, such as `{{info}}`.

pub mod ast;
pub mod batch;
pub mod emit;
pub mod events;
mod lexer;
mod machine;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
pub mod writer;

pub use ast::{
    Block, DefinitionItem, Diagnostic, Inline, ListItem, Params, Severity, Span, TableCell,
    TableRow, XwikiDoc,
};
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use events::{Event, EventIter, OwnedEvent, events};
pub use lexer::parse_params;
pub use parse::parse;
pub use writer::Writer;

impl rescribe_format_api::Parse for XwikiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl rescribe_format_api::Events for XwikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl rescribe_format_api::Emit for XwikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl rescribe_format_api::StreamingParse for XwikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl rescribe_format_api::StreamingWrite for XwikiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
