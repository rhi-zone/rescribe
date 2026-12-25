//! CommonMark parser and emitter wrapping pulldown-cmark.
//!
//! [`CmDoc`] implements the traits of `rescribe-format-api`:
//!
//! ```
//! use commonmark_fmt::{CmDoc, events::OwnedEvent};
//! use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"# Title\n";
//!
//! // AST reader and writer.
//! let (doc, diagnostics) = CmDoc::parse(input);
//! assert_eq!(doc.emit(), input);
//!
//! // Pull events, and write them.
//! let mut writer = CmDoc::writer(Vec::new());
//! for event in CmDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish().unwrap(), input);
//!
//! // Push chunks, and get events through a callback.
//! let mut parser = CmDoc::streaming_parser(|event: OwnedEvent| println!("{event:?}"));
//! parser.feed(b"# Ti");
//! parser.feed(b"tle\n");
//! parser.finish();
//! ```
//!
//! [`parse_str`] and [`events_str`] do the same for input known to be UTF-8.
//!
//! These recognize all extensions to CommonMark whose Cargo feature is on.
//! [`parse_with`], [`events_with`] and [`StreamingParser::with_extensions`] take
//! an [`Extensions`] to choose among them.
//!
//! # Limits of pulldown-cmark
//!
//! - [`StreamingParser`] buffers all of its input, because pulldown-cmark takes
//!   it as one `&str`. For the same reason, [`EventIter`] runs a first pass over
//!   the input before its first event.
//! - Table cells beyond the number of columns, which the spec says to ignore, are
//!   not in the AST or events. [`parse_str`] gives a diagnostic for them.

#[cfg(feature = "writer-streaming")]
mod delimiters;
mod options;
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod source;

#[cfg(feature = "reader-ast")]
pub mod ast;
#[cfg(all(feature = "reader-ast", feature = "writer-builder"))]
pub mod emit;
#[cfg(feature = "reader-ast")]
pub mod parse;

pub mod events;

#[cfg(feature = "reader-batch")]
pub mod batch;

#[cfg(feature = "writer-streaming")]
pub mod writer;
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(all(feature = "reader-ast", feature = "definition-lists"))]
pub use ast::DefinitionListItem;
#[cfg(all(feature = "reader-ast", feature = "frontmatter"))]
pub use ast::FrontMatter;
#[cfg(feature = "reader-ast")]
pub use ast::{Block, CmDoc, Inline, ListItem, plain_text};
#[cfg(all(feature = "reader-ast", feature = "tables"))]
pub use ast::{TableCell, TableRow};
pub use options::*;
#[cfg(feature = "reader-ast")]
pub use parse::{parse_str, parse_with};
pub use rescribe_format_api::{Diagnostic, Severity, Span};

pub use events::{Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events, events_str, events_with};

#[cfg(feature = "reader-batch")]
pub use batch::{Handler, StreamingParser};

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for CmDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(all(feature = "reader-ast", feature = "writer-builder"))]
impl rescribe_format_api::Emit for CmDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(all(feature = "reader-ast", feature = "reader-streaming"))]
impl rescribe_format_api::Events for CmDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    /// Invalid UTF-8 becomes U+FFFD; [`events()`](crate::events::events)
    /// returns `None` for it instead.
    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input, Extensions::COMPILED)
    }
}

#[cfg(all(feature = "reader-ast", feature = "reader-batch"))]
impl rescribe_format_api::StreamingParse for CmDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(all(feature = "reader-ast", feature = "writer-streaming"))]
impl rescribe_format_api::StreamingWrite for CmDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
