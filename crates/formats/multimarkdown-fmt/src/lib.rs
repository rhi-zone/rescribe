//! MultiMarkdown parser and emitter, built on `commonmark-fmt`.
//!
//! [`MmdDoc`] implements the traits of `rescribe-format-api`:
//!
//! ```
//! use multimarkdown_fmt::{MmdDoc, OwnedEvent};
//! use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"Title: Example\n\nSee[p. 23][#Doe:2006].\n\n[#Doe:2006]: John Doe.\n";
//!
//! // AST reader and writer.
//! let (doc, diagnostics) = MmdDoc::parse(input);
//! assert_eq!(doc.emit(), input);
//!
//! // Pull events, and write them.
//! let mut writer = MmdDoc::writer(Vec::new());
//! for event in MmdDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish().unwrap(), input);
//!
//! // Push chunks, and get events through a callback.
//! let mut parser = MmdDoc::streaming_parser(|event: OwnedEvent| println!("{event:?}"));
//! parser.feed(b"Title: Exa");
//! parser.feed(b"mple\n");
//! parser.finish();
//! ```
//!
//! # Supported syntax
//!
//! Beyond CommonMark: metadata, citations, glossary terms, abbreviations,
//! metadata variables, cross-references, heading labels, superscripts and
//! subscripts, and, from `commonmark-fmt`, tables, footnotes, definition lists,
//! strikethrough, task lists and `$` math.
//!
//! CriticMarkup, `{{file}}` transclusion, `{{TOC}}`, inline footnotes
//! (`[^some text]`) and link attributes are not recognized. They are kept as text.
//!
//! These are read as something else, with a diagnostic from `parse`:
//!
//! - a `[caption]` line right after a table, as a row
//! - a cell that spans columns (`| a ||`), as several cells
//! - further indented paragraphs of a note definition, as code
//!
//! `{{file}}`, `{{TOC}}` and variables are not replaced by what they stand for.
//!
//! # Limits of pulldown-cmark
//!
//! `commonmark-fmt` wraps pulldown-cmark, which takes the whole input as one
//! `&str`. So `StreamingParser` buffers all of its input, and `EventIter` runs a
//! first pass over the input before its first event.

#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod mask;
#[cfg(any(
    feature = "reader-ast",
    feature = "reader-streaming",
    feature = "writer-streaming"
))]
mod metadata;
mod options;
#[cfg(any(feature = "reader-ast", feature = "reader-streaming"))]
mod recognize;

#[cfg(feature = "reader-ast")]
pub mod ast;
#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
pub mod emit;
pub mod events;
#[cfg(feature = "reader-ast")]
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(feature = "writer-streaming")]
pub mod writer;

#[cfg(feature = "reader-ast")]
pub use ast::{
    FrontMatter, MmdBlock, MmdDefinitionListItem, MmdDoc, MmdInline, MmdListItem, MmdTableCell,
    MmdTableRow, plain_text,
};
#[cfg(feature = "reader-batch")]
pub use batch::{Handler, StreamingParser};
pub use events::{CmEvent, Event, OwnedEvent};
#[cfg(feature = "reader-streaming")]
pub use events::{EventIter, events, events_str};
pub use options::*;
#[cfg(feature = "reader-ast")]
pub use parse::parse_str;
pub use rescribe_format_api::{Diagnostic, Severity, Span};
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

#[cfg(feature = "reader-ast")]
impl rescribe_format_api::Parse for MmdDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl rescribe_format_api::Emit for MmdDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

#[cfg(all(feature = "reader-ast", feature = "reader-streaming"))]
impl rescribe_format_api::Events for MmdDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    /// Invalid UTF-8 becomes U+FFFD; [`events()`](crate::events::events)
    /// returns `None` for it instead.
    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::from_bytes(input)
    }
}

#[cfg(all(feature = "reader-ast", feature = "reader-batch"))]
impl rescribe_format_api::StreamingParse for MmdDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(all(feature = "reader-ast", feature = "writer-streaming"))]
impl rescribe_format_api::StreamingWrite for MmdDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
