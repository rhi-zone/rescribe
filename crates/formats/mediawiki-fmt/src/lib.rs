//! MediaWiki markup (wikitext) parser, AST and writer.
//!
//! [`MediawikiDoc`] implements the shared `rescribe-format-api` traits:
//!
//! ```
//! use mediawiki_fmt::{Emit, Events, MediawikiDoc, Parse, StreamingParse, StreamingWrite};
//! use mediawiki_fmt::OwnedEvent;
//!
//! let input = b"== Title ==\n\nSome '''bold''' text.\n";
//!
//! // Tree
//! let (doc, diagnostics) = MediawikiDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // Pull iterator, borrowing from the input
//! let mut writer = MediawikiDoc::writer(Vec::new());
//! for event in MediawikiDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // Chunked input
//! let mut count = 0;
//! let mut parser = MediawikiDoc::streaming_parser(|_: OwnedEvent| count += 1);
//! input.chunks(5).for_each(|chunk| parser.feed(chunk));
//! parser.finish();
//! assert_eq!(count, MediawikiDoc::events(input).count());
//! ```
//!
//! # Scope
//!
//! The parser reads wikitext as it is stored. It does not expand templates,
//! which needs the wiki's database: `{{...}}` is kept verbatim, and markup that
//! only makes sense after expansion (a table opened by one template and closed
//! by another) is read as it stands. Content of extension tags other than
//! `<ref>` is kept verbatim too. `RFC 1234`, `ISBN ...` and `~~~~` stay text.
//!
//! The `rescribe` feature (off by default) adds the `rescribe` module, which
//! translates to and from rescribe's `Document`.

// Each API uses part of the shared helpers.
#![cfg_attr(
    not(all(
        feature = "reader-ast",
        feature = "reader-streaming",
        feature = "reader-batch",
        feature = "writer-streaming",
        feature = "writer-builder"
    )),
    allow(dead_code)
)]

pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "reader-ast")]
mod block;
#[cfg(feature = "writer-builder")]
pub mod emit;
#[cfg(any(feature = "reader-streaming", feature = "reader-batch"))]
mod event_sink;
pub mod events;
#[cfg(feature = "reader-ast")]
mod inline;
mod lex;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(feature = "reader-ast")]
mod scan;
#[cfg(feature = "reader-ast")]
mod sink;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Block, DefinitionItem, DefinitionKind, Diagnostic, HtmlTag, Inline, LinkKind, ListItem,
    MediawikiDoc, Severity, Span, TableCaption, TableCell, TableRow,
};
#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, Handler, StreamingParser};
pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events};
pub use lex::attribute;
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl Parse for MediawikiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for MediawikiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for MediawikiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for MediawikiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for MediawikiDoc {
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
