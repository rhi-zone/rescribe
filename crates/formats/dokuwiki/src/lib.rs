//! DokuWiki parser, AST, events and writer.
//!
//! The grammar is that of DokuWiki's own parser with its default configuration, without
//! Markdown. These things differ:
//!
//! - `<html>`, `<HTML>`, `<php>` and `<PHP>`, which DokuWiki moved to a plugin, are recognized.
//! - Blockquotes and lists nest at most 100 levels deep.
//! - An indented line after a table is text. DokuWiki takes it for part of an unfinished cell,
//!   which it drops, and continues the table with a row on the next line.
//! - `((` in a list or table in a footnote is text. DokuWiki takes it for the start of a footnote
//!   but doesn't show one.
//!
//! A `))` in a list or table in a footnote doesn't end the footnote, in DokuWiki too. If no
//! other follows, the footnote runs to the end of the document.
//!
//! Conversions that depend on a wiki's settings and don't change the text (quotation marks,
//! acronyms, CamelCase links, blocked words) aren't modeled. Syntax from plugins is text.
//!
//! The optional `rescribe` feature adds translation to and from rescribe's `Document`.

#![deny(unsafe_code)]

pub mod ast;
pub mod batch;
pub mod emit;
pub mod events;
mod machine;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod scan;
pub mod writer;

pub use ast::{
    Align, Block, Diagnostic, DokuwikiDoc, Image, Inline, LinkLabel, LinkSyntax, ListItem,
    Separator, Severity, Span, TableCell, TableRow, entity_replacement,
};
pub use batch::{BatchParser, BatchSink, Handler, Parsed, SpannedParser, StreamingParser};
pub use emit::collect_inline_text;
pub use events::{Event, EventIter, OwnedEvent, events};
pub use parse::parse;
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

impl Parse for DokuwikiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

impl Emit for DokuwikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self)
    }
}

impl Events for DokuwikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl StreamingParse for DokuwikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for DokuwikiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
