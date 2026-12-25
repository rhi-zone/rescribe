//! POD (Plain Old Documentation) parser, writer, and AST, following perlpod and
//! perlpodspec.
//!
//! [`PodDoc`] implements the `rescribe-format-api` traits:
//!
//! ```
//! use pod_fmt::{Emit, Events, Parse, PodDoc, StreamingParse, StreamingWrite};
//!
//! let input = b"=head1 NAME\n\nB<pod> text\n";
//!
//! // The whole tree, with diagnostics.
//! let (doc, diagnostics) = PodDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! let bytes = doc.emit();
//!
//! // Events, parsed as they are pulled, borrowing from the input.
//! let mut writer = PodDoc::writer(Vec::new());
//! for event in PodDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), bytes);
//!
//! // Events pushed to a callback, from input that arrives in chunks.
//! let mut count = 0;
//! let mut parser = PodDoc::streaming_parser(|_| count += 1);
//! parser.feed(input);
//! parser.finish();
//! assert_eq!(count, 9);
//! ```
//!
//! # Encodings
//!
//! An `=encoding` line decides how the input is read, if it names UTF-8 or a
//! single-byte encoding that Perl's Encode calls `iso-8859-*`, `cp125*`,
//! `cp874`, `koi8-r`, `koi8-u` or `MacRoman`. Without one, the first non-ASCII
//! character tells UTF-8 from CP-1252, as perlpodspec suggests. Text in any other
//! encoding gets a diagnostic and is read byte by byte, so that writing it
//! restores it.
//!
//! Output is in the declared encoding too, or UTF-8. [`parse_text`] is for text
//! that is already decoded.
//!
//! The `rescribe` feature, off by default, adds conversion to and from
//! rescribe's `Document`.

pub mod ast;
mod charset;
mod entities;
pub mod events;
mod inline;
pub mod link;
pub mod parse;

#[cfg(test)]
mod alloc_probe;

#[cfg(feature = "reader-batch")]
pub mod batch;
#[cfg(feature = "writer-builder")]
mod emit;
#[cfg(feature = "rescribe")]
pub mod rescribe;
#[cfg(feature = "writer-streaming")]
pub mod writer;

pub use ast::{
    Block, DefinitionItem, Diagnostic, FormatCode, Inline, ListItem, PodDoc, Severity, Span,
    collect_inline_text, entity_text,
};
pub use entities::resolve_entity;
pub use events::{Event, OwnedEvent};
pub use link::{LinkKind, LinkTarget};
pub use parse::parse_text;
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};

#[cfg(feature = "reader-batch")]
pub use batch::{BatchParser, BatchSink, Handler, StreamingParser};
#[cfg(feature = "reader-streaming")]
pub use events::EventIter;
#[cfg(feature = "writer-streaming")]
pub use writer::Writer;

impl Parse for PodDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

#[cfg(feature = "writer-builder")]
impl Emit for PodDoc {
    fn emit(&self) -> Vec<u8> {
        emit::build(self)
    }
}

#[cfg(feature = "reader-streaming")]
impl Events for PodDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        EventIter::new(input)
    }
}

#[cfg(feature = "reader-batch")]
impl StreamingParse for PodDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

#[cfg(feature = "writer-streaming")]
impl StreamingWrite for PodDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(all(test, feature = "reader-streaming", feature = "writer-builder"))]
mod tests;
