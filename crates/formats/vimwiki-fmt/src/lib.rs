//! VimWiki parser, AST, and writers, for vimwiki's default syntax (`:help vimwiki-syntax`).
//!
//! [`VimwikiDoc`] implements all five `rescribe-format-api` traits: `Parse`, `Events`,
//! `StreamingParse`, `Emit` and `StreamingWrite`. [`parse::parse`] and [`events::events`] take a
//! `&str` directly.
//!
//! Where the help file is silent, the parser follows vimwiki's own HTML converter
//! (`autoload/vimwiki/html.vim`), except that:
//!
//! - `{{{code}}}` within a line is inline code;
//! - a link's description may contain markup, as in pandoc, and a style may contain inline code or
//!   single characters of its own delimiter (`,,a, b,,`);
//! - no link, code, image or tag reaches across a `%%+ … +%%` comment on its line, and none is
//!   looked for in a code or math block;
//! - a comment or placeholder line does not interrupt the paragraph, table or quote around it, but
//!   ends a definition list, and ends a list when it follows a blank line unindented;
//! - text indented well beyond its list item is a paragraph, not preformatted, and an indented
//!   heading after a blank line ends the list;
//! - nesting of lists and of `>` quotes is limited to 100 levels.

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod block;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod inline;
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod line;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod sink;
pub mod table;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Block, CellKind, CodeDelimiter, ColumnAlign, CommentStyle, Definition, DefinitionItem,
    Diagnostic, Inline, ListItem, PlaceholderKind, QuoteStyle, Severity, Span, TableCell, TableRow,
    VimwikiDoc,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, Handler, SpannedParser, StreamingParser};
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
pub use events::{Event, OwnedEvent};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for VimwikiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse_bytes(input)
    }
}

#[cfg(feature = "writer-builder")]
impl rescribe_format_api::Emit for VimwikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl rescribe_format_api::Events for VimwikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input)
    }
}

#[cfg(feature = "reader-batch")]
impl rescribe_format_api::StreamingParse for VimwikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl rescribe_format_api::StreamingWrite for VimwikiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
