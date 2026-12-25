//! AsciiDoc parser, AST and writer.
//!
//! [`AsciiDoc`] implements the API traits of `rescribe-format-api`:
//!
//! ```
//! use asciidoc::{AsciiDoc, Emit, Events, Parse, StreamingParse, StreamingWrite};
//!
//! let input = b"== Title\n\nSome *text*.\n";
//!
//! let (doc, diagnostics) = AsciiDoc::parse(input);
//! assert!(diagnostics.is_empty());
//! assert_eq!(doc.emit(), input);
//!
//! // Pull events from input in memory, push events into a sink.
//! let mut writer = AsciiDoc::writer(Vec::new());
//! for event in AsciiDoc::events(input) {
//!     writer.write_event(event);
//! }
//! assert_eq!(writer.finish(), input);
//!
//! // Input in chunks.
//! let mut count = 0;
//! let mut parser = AsciiDoc::streaming_parser(|_event| count += 1);
//! parser.feed(b"== Ti");
//! parser.feed(b"tle\n");
//! parser.finish();
//! assert_eq!(count, 5);
//! ```
//!
//! All readers run the same block and inline parsers and differ in who holds
//! the input and who takes the events.
//!
//! The language is that of <https://docs.asciidoctor.org/asciidoc/latest/>,
//! with Asciidoctor's behavior where the documentation leaves a case open.
//! Preprocessor directives (`include`, `ifdef`, …) are kept as nodes and not
//! evaluated. Input is never rejected: what isn't valid markup is text.
//!
//! The `rescribe` feature adds conversion to and from rescribe's `Document`.

mod ast;
mod attrs;
pub mod batch;
mod block;
mod emit;
mod events;
mod inline;
mod markup;
mod parse;
#[cfg(all(
    feature = "rescribe",
    any(feature = "reader-ast", feature = "writer-builder")
))]
pub mod rescribe;
mod sink;
mod source;
mod table;
mod tree;
pub mod writer;

pub use ast::*;
pub use batch::{BatchParser, BatchSink, StreamingParser};
pub use emit::emit_with_diagnostics;
pub use events::{Event, EventIter, OwnedEvent};
pub use parse::{parse_inline_content, parse_str};
pub use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
pub use writer::Writer;

/// Iterate over the events of an AsciiDoc document.
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter::new(input)
}

impl Parse for AsciiDoc {
    fn parse(input: &[u8]) -> (Self, Vec<Diagnostic>) {
        parse::parse(input)
    }
}

impl Emit for AsciiDoc {
    fn emit(&self) -> Vec<u8> {
        emit_with_diagnostics(self).0
    }
}

impl Events for AsciiDoc {
    type Event<'a> = Event<'a>;
    type EventIter<'a> = EventIter<'a>;

    /// Invalid UTF-8 is replaced by U+FFFD.
    fn events(input: &[u8]) -> EventIter<'_> {
        let mut map = source::SpanMap::default();
        let text = source::decode(input, 0, 0, &mut map);
        let is_valid = map.is_identity();
        let mut events = EventIter::from_decoded(text, map);
        if !is_valid {
            events.add_diagnostic(parse::invalid_utf8(input.len()));
        }
        events
    }
}

impl StreamingParse for AsciiDoc {
    type Event = OwnedEvent;
    type Parser<H: Handler<OwnedEvent>> = StreamingParser<H>;

    fn streaming_parser<H: Handler<OwnedEvent>>(handler: H) -> StreamingParser<H> {
        StreamingParser::new(handler)
    }
}

impl StreamingWrite for AsciiDoc {
    type Writer<W: std::io::Write> = Writer<W>;

    fn writer<W: std::io::Write>(sink: W) -> Writer<W> {
        Writer::new(sink)
    }
}

#[cfg(test)]
mod tests;
