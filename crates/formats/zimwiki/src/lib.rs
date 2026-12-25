//! ZimWiki parser, AST, and writers.
//!
//! Reads and writes the wiki text of the [Zim](https://zim-wiki.org) desktop
//! wiki, format version `zim 0.6`, as Zim's own parser
//! (`zim/formats/wiki.py`) defines it. Zim has no block quotes: a line
//! starting with `>` is text.
//!
//! [`ZimwikiDoc`] implements the traits of `rescribe-format-api`: `Parse`,
//! `Events`, `StreamingParse`, `Emit`, and `StreamingWrite`. The reader APIs
//! share the block state machine and the inline scanner, and each builds its
//! own output from them.
//!
//! ZimWiki has no escapes outside of tables, so not every tree can be written.
//! [`ZimwikiDoc::emit_checked`] reports what reads back differently.
//!
//! No input is an error. Malformed markup is text, and invalid UTF-8 is
//! replaced by U+FFFD; `Parse` reports both as diagnostics.
//!
//! Differences from Zim. Where Zim loses input:
//! - A link without a target (`[[]]`) is text; Zim drops it.
//! - Of the brackets closing a link, only those beyond the last two can be
//!   given back to the text. Zim gives back as many as are unmatched in the
//!   label and loses characters if they aren't all at its end.
//! - An escaped pipe at the end of a table row stays in its cell.
//! - Image options unknown to Zim are kept after a known one.
//! - A page header without a value stays empty. Zim takes the next line for
//!   its value.
//!
//! Where the meaning would change when the page is written and read again:
//! - A list item of the other kind (numbered or not) always starts a new
//!   list. Zim misses this after a nested list and for `•`, and renumbers the
//!   item.
//! - Four spaces indent the lines of `'''` and `{{{` blocks like a tab, as
//!   they do elsewhere. To Zim such a line is text until it saves the page
//!   with tabs.
//! - Short table rows aren't padded.
//! - The type of an object keeps its case. Zim lowercases it.
//! - An image with a `type` option stays an image with that option. Zim turns
//!   it into an object.
//!
//! Where the source is ambiguous:
//! - Page headers are only read if the first is
//!   `Content-Type: text/x-zim-wiki`. Zim takes any leading `Name: value`
//!   lines of a file for headers, and none in text from elsewhere.
//! - The `?` of an image starts options only if the first is one Zim knows.
//!   Zim cuts the address at any `?`.
//!
//! Where Zim follows accidents of its regular expressions or of Python:
//! - The end of the input ends a line. Zim wants a newline after rules,
//!   tables and closing lines.
//! - `{{{` and `{{id:` don't continue on the next line, and an object needs a
//!   type.
//! - A rejected `www.` address that is also an email address links as a
//!   whole. Zim links it without its first letter.
//! - Only `\n` and `\r\n` end lines, not a lone `\r` or U+2028, and U+2029
//!   isn't replaced by a space.
//! - "Word" and whitespace characters are Rust's, which differ from Python's
//!   for combining marks and some control characters.
//!
//! Not supported: `{{{table:` objects, an obsolete way to write tables, stay
//! objects, and the rules of formats before `zim 0.6` aren't applied.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod block;
#[cfg(feature = "writer-builder")]
mod check;
#[cfg_attr(not(feature = "writer-builder"), allow(dead_code))]
mod emit;
pub mod events;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod inline;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod text;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Align, Block, Checkbox, Column, Diagnostic, Header, Inline, ListItem, Marker, Severity, Span,
    TableCell, TableRow, ZimwikiDoc, object_attributes,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Event, OwnedEvent};
pub use inline::is_url_link;
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for ZimwikiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl rescribe_format_api::Emit for ZimwikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl rescribe_format_api::Events for ZimwikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(feature = "reader-batch")]
impl rescribe_format_api::StreamingParse for ZimwikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl rescribe_format_api::StreamingWrite for ZimwikiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(
    test,
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-builder"
))]
mod tests;
