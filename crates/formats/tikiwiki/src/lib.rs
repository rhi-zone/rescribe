//! TikiWiki parser, AST and writer.
//!
//! Follows Tiki's [Wiki Syntax documentation](https://doc.tiki.org/Wiki-Syntax)
//! and, where that is silent, what Tiki's own parser does. Where versions
//! differ this is Tiki 27 and later: a blank line does not end a list, and
//! `\|` is a pipe in a table cell. Where the behavior depends on a site
//! setting, both forms are accepted: table rows are separated by line breaks
//! or, if the table is a line of its own, by `||`.
//!
//! # Differences from Tiki
//!
//! - `{QUOTE()}`, `{DIV()}`, `{CENTER()}` and `{BOX()}` at the start of a
//!   block are read as containers before it is known whether they are closed,
//!   so that long ones can be streamed. When one is not, it runs to the end of
//!   the input, with a diagnostic; Tiki would show the tag as text.
//! - Tables are read in paragraphs, but not within a heading or list item,
//!   where they are text, with a diagnostic.
//! - Not interpreted, and kept as text, as they depend on site settings:
//!   CamelCase links and the `))Word((` that prevents them, bare URLs, and
//!   `%dynamic variables%`.
//! - The content of `~pre~` is kept as is, although Tiki interprets it.
//!
//! # API
//!
//! Each is behind the feature in parentheses; all are on by default.
//!
//! - `parse()` (`reader-ast`): the whole tree
//! - `tikiwiki_events()` (`reader-streaming`): an iterator over events
//! - `StreamingParser` and `BatchParser` (`reader-batch`): events or the tree
//!   from input that arrives in chunks
//! - [`TikiwikiDoc`]'s `emit()` (`writer-builder`) and `Writer`
//!   (`writer-streaming`): markup from a tree or from events
//!
//! The `rescribe` feature, off by default, adds conversion from and to
//! rescribe's `Document`.

#![deny(unsafe_code)]

pub mod ast;
pub mod events;

#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod block;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod decode;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod inline;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod scan;
#[cfg_attr(not(feature = "reader-streaming"), allow(dead_code))]
mod sink;
#[cfg_attr(
    not(all(feature = "reader-ast", feature = "writer-streaming")),
    allow(dead_code)
)]
mod syntax;
#[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
mod tree;

#[cfg(feature = "reader-ast")]
pub mod parse;

#[cfg(feature = "reader-batch")]
pub mod batch;

#[cfg(feature = "writer-builder")]
pub mod emit;

#[cfg(feature = "writer-streaming")]
pub mod writer;

#[cfg(feature = "rescribe")]
#[cfg_attr(not(feature = "writer-builder"), allow(dead_code))]
pub mod rescribe;

pub use ast::{
    Block, ContainerKind, DefinitionItem, Diagnostic, Fold, HeadingNumbering, Inline, ListItem,
    Params, RowDelimiter, Severity, Span, TableCell, TableRow, TikiwikiDoc, code_language,
    collect_inline_text,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events as tikiwiki_events};
#[cfg(feature = "reader-ast")]
pub use parse::{parse, parse_bytes};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use syntax::{format_params, parse_params};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for TikiwikiDoc {
    /// Invalid UTF-8 is replaced by U+FFFD, with a diagnostic.
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for TikiwikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for TikiwikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    /// Invalid UTF-8 is replaced by U+FFFD, which takes a copy of the input.
    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_cow(String::from_utf8_lossy(input))
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for TikiwikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for TikiwikiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
