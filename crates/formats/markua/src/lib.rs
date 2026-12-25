//! Markua (Leanpub) parser, emitter, and AST.
//!
//! Implements [Markua 0.30](https://markua.com): CommonMark with tables,
//! attribute lists, asides and blurbs, footnotes, definition lists, quizzes,
//! and the rest of what books need.
//!
//! [`MarkuaDoc`] implements the traits of `rescribe-format-api`, one per way to
//! read or write:
//!
//! ```rust
//! use markua::{Emit, Events, MarkuaDoc, MarkuaEvent, Parse};
//!
//! let (doc, diagnostics) = MarkuaDoc::parse(b"# Hello\n\nWorld.\n");
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), b"# Hello\n\nWorld.\n");
//!
//! let mut events = MarkuaDoc::events(b"World.\n");
//! assert_eq!(events.next(), Some(MarkuaEvent::StartParagraph));
//! ```
//!
//! - [`Parse`]: bytes to [`MarkuaDoc`].
//! - [`Events`]: an iterator over [`MarkuaEvent`]s of bytes in memory.
//! - [`StreamingParse`]: chunks of bytes to events for a [`Handler`].
//! - [`Emit`]: [`MarkuaDoc`] to bytes.
//! - [`StreamingWrite`]: events to an [`std::io::Write`].
//!
//! The readers accept any input. What is malformed stays as text or as raw
//! content, and [`Parse`] reports it as a [`Diagnostic`].
//!
//! The `rescribe` feature (off by default) adds the translation to and from
//! rescribe's `Document`.

pub mod ast;
pub mod batch;
mod block;
mod content;
pub mod emit;
mod entities;
pub mod events;
mod inline;
pub mod parse;
mod punctuation;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod scan;
pub mod settings;
mod sink;
pub mod writer;

pub use ast::{Block, Diagnostic, Inline, MarkuaDoc, Severity, Span, TableRow};
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
pub use emit::collect_inline_text;
pub use events::{EventIter, MarkuaEvent, OwnedMarkuaEvent, events_str};
pub use parse::parse_str;
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

/// How deep the readers nest blocks, and inlines within a block. Markers
/// beyond it are text, so that code that recurses over the tree, such as its
/// `Drop`, cannot overflow the stack.
pub const MAX_NESTING: usize = 128;

impl Parse for MarkuaDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl Emit for MarkuaDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl Events for MarkuaDoc {
    type Event<'a> = MarkuaEvent<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

impl StreamingParse for MarkuaDoc {
    type Event = OwnedMarkuaEvent;
    type Parser<H: Handler<OwnedMarkuaEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedMarkuaEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for MarkuaDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod tests;
