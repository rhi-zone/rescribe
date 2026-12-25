//! RTF 1.9.1 reader and writer.
//!
//! [`RtfDoc`] implements the `rescribe-format-api` traits:
//!
//! ```
//! use rescribe_format_api::{Emit, Events, Parse, StreamingParse};
//! use rtf_fmt::{OwnedEvent, RtfDoc};
//!
//! let input = br"{\rtf1\ansi Hello {\b world}\par}";
//!
//! // The whole tree.
//! let (doc, diagnostics) = RtfDoc::parse(input);
//! assert!(diagnostics.is_empty());
//!
//! // One event at a time, from input in memory.
//! let events: Vec<_> = RtfDoc::events(input).collect();
//!
//! // The same events, from input that arrives in chunks.
//! let mut streamed = Vec::new();
//! let mut parser = RtfDoc::streaming_parser(|event: OwnedEvent| streamed.push(event));
//! input.chunks(4).for_each(|chunk| parser.feed(chunk));
//! parser.finish();
//! assert_eq!(events, streamed);
//!
//! let rtf = doc.emit();
//! # assert_eq!(RtfDoc::parse(&rtf).0.strip_spans(), doc.strip_spans());
//! ```
//!
//! [`sem_writer::Writer`] writes a document from its events. For tools that
//! work on the notation rather than the document there are [`token_events`],
//! [`batch::BatchSink`] and [`writer::Writer`].
//!
//! Nothing in the input is dropped: what has no node of its own is kept as RTF
//! source. Parsing accepts any input; malformed parts become text or raw nodes
//! and are reported as [`Diagnostic`]s.
//!
//! The `encoding` feature, on by default, decodes Chinese, Japanese and Korean
//! text given in a code page. The `rescribe` feature adds conversion to and
//! from rescribe's `Document`.

#[cfg(test)]
mod alloc_probe;
mod ast;
pub mod batch;
mod build;
mod codepage;
mod emit;
mod events;
mod format;
mod lex;
mod machine;
mod para;
mod parse;
mod props;
mod raw;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod sem_events;
pub mod sem_writer;
mod tables;
mod words;
pub mod writer;

pub use ast::{
    Align, Block, Color, Diagnostic, Font, Inline, RtfDoc, Severity, Span, TableCell, TableRow,
    UnderlineKind,
};
pub use events::{TokenEvent, token_events, token_events_str};
pub use parse::parse_str;
pub use sem_events::{Event, OwnedEvent, SemanticEventIter, events_str};
pub use tables::{Picture, collect_used_colors, collect_used_fonts, picture, picture_rtf};

impl rescribe_format_api::Parse for RtfDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl rescribe_format_api::Emit for RtfDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self).into_bytes()
    }
}

impl rescribe_format_api::Events for RtfDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = SemanticEventIter<'a>;

    fn events(input: &[u8]) -> SemanticEventIter<'_> {
        SemanticEventIter::new(input)
    }
}

impl rescribe_format_api::StreamingParse for RtfDoc {
    type Event = OwnedEvent;
    type Parser<H: rescribe_format_api::Handler<OwnedEvent>> = batch::StreamingParser<H>;

    fn streaming_parser<H: rescribe_format_api::Handler<OwnedEvent>>(
        handler: H,
    ) -> batch::StreamingParser<H> {
        batch::StreamingParser::new(handler)
    }
}

impl rescribe_format_api::StreamingWrite for RtfDoc {
    type Writer<W: std::io::Write> = sem_writer::Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> sem_writer::Writer<W> {
        sem_writer::Writer::new(sink)
    }
}
