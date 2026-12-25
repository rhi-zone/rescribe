//! txt2tags (t2t) parser, tree and writer.
//!
//! Implements the [txt2tags markup rules](https://txt2tags.org/rules.html), and the behavior of the
//! reference implementation where the rules are silent. Three ways to read ([`parse`], [`events()`]
//! and [`StreamingParser`]) share one line-driven parser; [`emit`](emit()) and [`Writer`] write.
//!
//! **The first three lines are the header** (title, author, date), whatever they contain. A document
//! without a header must start with a blank line; for a fragment, prepend `"\n"`. [`parse`] warns when
//! header lines look like markup. Only it and [`BatchParser`] return diagnostics; the event readers
//! don't.
//!
//! What the tree does not keep: indentation, spaces at line ends, blank lines between the items of
//! a list, and the alignment spaces of empty table cells. Settings (`%!key: value`) are kept as
//! comments and not carried out; `%!include` does not read files, which gives a diagnostic.
//!
//! The optional `rescribe` feature adds a translation to and from rescribe's `Document`.

pub mod ast;
pub mod batch;
pub mod emit;
pub mod events;
mod inline;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
pub mod writer;

pub use ast::{
    Block, CellAlign, CommentKind, Diagnostic, Inline, Severity, Span, T2tDoc, TableCell,
    TableComment, TableRow,
};
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use emit::emit;
pub use events::{Event, EventIter, OwnedEvent, events};
pub use parse::{parse, parse_str};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

/// Invalid UTF-8 is replaced with U+FFFD.
impl Parse for T2tDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

impl Emit for T2tDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self).into_bytes()
    }
}

/// Invalid UTF-8 is replaced with U+FFFD.
impl Events for T2tDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl StreamingParse for T2tDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for T2tDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod tests;
