//! The chunk-driven readers.
//!
//! ```
//! use tei_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"<TEI><p>Hel");
//! parser.feed(b"lo</p></TEI>");
//! let diagnostics = parser.finish();
//! assert!(diagnostics.is_empty());
//! assert_eq!(events.len(), 5);
//! ```

pub use rescribe_format_api::Handler;

use crate::ast::Diagnostic;
use crate::events::{Event, EventSink, OwnedEvent};
use crate::machine::Machine;
use crate::tree::Sink;
use crate::utf16::Utf16;

#[derive(Default)]
struct Input {
    machine: Machine,
    /// The unfinished end of the input so far, as UTF-8 if the input is UTF-16.
    buffer: Vec<u8>,
    /// Whether there was enough input to tell if it is UTF-16.
    detected: bool,
}

impl Input {
    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'a> Sink<'a>) {
        if self.detected {
            self.machine.receive(chunk, &mut self.buffer);
        } else {
            self.buffer.extend_from_slice(chunk);
            if self.buffer.len() < 2 {
                return;
            }
            self.detected = true;
            if let Some((converter, mark)) = Utf16::detect(&self.buffer) {
                (self.machine, self.buffer) =
                    Machine::for_unfinished_utf16(converter, &self.buffer[mark..]);
            }
        }
        while self.machine.step(&self.buffer, false, sink) {}
        let consumed = self.machine.consumed();
        if consumed > 0 {
            self.buffer.drain(..consumed);
            self.machine.discard(consumed);
        }
    }

    fn finish(mut self, sink: &mut impl for<'a> Sink<'a>) -> Vec<Diagnostic> {
        self.machine.receive_end(&mut self.buffer);
        while self.machine.step(&self.buffer, true, sink) {}
        self.machine.diagnostics
    }
}

/// Parses input that arrives in chunks, split anywhere, and hands each event to a handler as soon
/// as it is complete.
///
/// It keeps the unfinished token or run of text, the names of the open elements, the entities the
/// document declares, and at most 1,000 diagnostics.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    input: Input,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            input: Input::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let handler = &mut self.handler;
        let mut sink = EventSink(|event: Event<'_>| handler.handle(event.into_owned()));
        self.input.feed(chunk, &mut sink);
    }

    /// Handle what the last chunks left unfinished, and close the elements still open.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        let handler = &mut self.handler;
        let mut sink = EventSink(|event: Event<'_>| handler.handle(event.into_owned()));
        self.input.finish(&mut sink)
    }
}

/// Builds the tree from input that arrives in chunks, without keeping the input.
#[cfg(feature = "reader-ast")]
#[derive(Default)]
pub struct BatchParser {
    tree: crate::tree::TreeBuilder,
    input: Input,
    len: usize,
}

#[cfg(feature = "reader-ast")]
impl BatchParser {
    pub fn new() -> Self {
        BatchParser::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.len += chunk.len();
        self.input.feed(chunk, &mut self.tree);
    }

    pub fn finish(mut self) -> (crate::ast::TeiDoc, Vec<Diagnostic>) {
        let diagnostics = self.input.finish(&mut self.tree);
        (self.tree.finish(self.len), diagnostics)
    }
}
