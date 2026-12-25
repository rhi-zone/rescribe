//! ANSI terminal escape sequence parser, emitter, and AST.
//!
//! Standalone crate with no rescribe dependency by default. The optional
//! `rescribe` feature (default off) adds `crate::rescribe::{parse, emit}`, a
//! thin adapter that translates `ansi_fmt::AnsiDoc` to and from rescribe's
//! `Document` IR.
//!
//! # API
//!
//! ## AST (direct parse)
//!
//! ```rust
//! use ansi_fmt::AnsiDoc;
//! use rescribe_format_api::{Emit, Parse};
//!
//! let (doc, diagnostics) = AnsiDoc::parse(b"\x1b[1mHello\x1b[0m world");
//! let output = doc.emit();
//! ```
//!
//! ## Streaming (pull iterator)
//!
//! ```rust
//! use ansi_fmt::AnsiDoc;
//! use rescribe_format_api::Events;
//!
//! for event in AnsiDoc::events(b"\x1b[1mHello\x1b[0m") {
//!     // process event
//! }
//! ```
//!
//! ## Chunked input and event-driven output
//!
//! See [`batch::StreamingParser`] and [`writer::Writer`].

pub mod ast;
pub mod batch;
pub mod emit;
pub mod events;
pub mod parse;
#[cfg(feature = "rescribe")]
pub mod rescribe;
mod scan;
mod style;
pub mod writer;

pub use ast::{
    AnsiDoc, AnsiNode, Color, CursorDirection, CursorSaveForm, Diagnostic, EraseMode, Frame,
    LineEnding, PositionForm, Script, Severity, Span, StringKind, StringPart, StringTerminator,
    Style, UnderlineShape,
};
pub use batch::{BatchParser, Handler, StreamingParser};
pub use emit::collect_text;
pub use events::{Event, EventIter, OwnedEvent};
pub use parse::{parse_str, strip_ansi};
pub use rescribe_format_api::{Emit, Events, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

impl Parse for AnsiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl Emit for AnsiDoc {
    fn emit(&self) -> Vec<u8> {
        emit::emit(self)
    }
}

impl Events for AnsiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    fn events(input: &[u8]) -> EventIter<'_> {
        events::events(input)
    }
}

impl StreamingParse for AnsiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for AnsiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}
