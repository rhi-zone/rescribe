//! Man page (groff `man` macros) parser, AST and writer.
//!
//! [`ManDoc`] implements the traits of `rescribe-format-api`:
//!
//! | API | Entry point | Memory |
//! |---|---|---|
//! | [`Parse`] | [`parse()`] | the tree |
//! | [`Events`] | [`events()`] | the open constructs and one line |
//! | [`StreamingParse`] | [`StreamingParser`], or [`BatchParser`] for a tree | the open constructs and one line |
//! | [`Emit`] | [`emit()`] | the output |
//! | [`StreamingWrite`] | [`Writer`] | one macro argument, and up to 4 KiB of output |
//!
//! "One line" includes the lines joined to it by an escaped newline, and a macro
//! definition, conditional block or preprocessor table counts as one, too: these
//! are kept verbatim. Diagnostics add up until they are taken. The macros themselves aren't interpreted, so a page that
//! defines its own is only understood as far as it uses the standard ones.
//!
//! The optional `rescribe` feature adds `man_fmt::rescribe`, which translates to
//! and from rescribe's `Document`.

#![deny(unsafe_code)]

pub mod ast;
pub mod batch;
pub mod emit;
mod escape;
pub mod events;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sink;
#[cfg(test)]
mod test_alloc;
#[cfg(test)]
mod tests;
mod tree;
pub mod writer;

pub use ast::{
    Block, DefinitionItem, DefinitionTerm, Diagnostic, Inline, InlineMacro, LinkForm, ListItem,
    ManDoc, ParagraphForm, Severity, Span, TagForm,
};
pub use batch::{BatchParser, Handler, StreamingParser};
pub use emit::emit;
pub use events::{EventIter, ManEvent, OwnedManEvent, events};
pub use parse::{parse, parse_bytes};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

/// [`events()`] for a string.
pub fn man_events(input: &str) -> EventIter<'_> {
    events::events(input.as_bytes())
}

impl Parse for ManDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

impl Emit for ManDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl Events for ManDoc {
    type Event<'a> = ManEvent<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

impl StreamingParse for ManDoc {
    type Event = OwnedManEvent;
    type Parser<H: Handler<OwnedManEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedManEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for ManDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
