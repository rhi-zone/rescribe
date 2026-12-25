//! Chunk-driven parsing. Chunks may split the input anywhere, including
//! inside a UTF-8 sequence.
//!
//! ```
//! use creole::batch::StreamingParser;
//! use creole::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"= Hel");
//! p.feed(b"lo\n\nA paragraph.\n");
//! p.finish();
//! assert_eq!(events[0], OwnedEvent::StartHeading { level: 1 });
//! ```

use crate::ast::{CreoleDoc, Diagnostic};
use crate::events::{Event, EventSink, OwnedEvent, Push};
use crate::machine::{Machine, Sink};
use crate::parse::{TreeBuilder, feed_line};
pub use rescribe_format_api::Handler;

/// Splits chunks into lines and feeds them to the machine, keeping only an
/// unfinished line.
#[derive(Default)]
struct Feeder {
    machine: Machine,
    partial: Vec<u8>,
    /// Input offset of the current line.
    offset: usize,
}

impl Feeder {
    fn feed<S: for<'l> Sink<'l>>(&mut self, chunk: &[u8], sink: &mut S) {
        for piece in chunk.split_inclusive(|&b| b == b'\n') {
            if !piece.ends_with(b"\n") {
                self.partial.extend_from_slice(piece);
                return;
            }
            if self.partial.is_empty() {
                self.line(piece, sink);
            } else {
                let mut line = std::mem::take(&mut self.partial);
                line.extend_from_slice(piece);
                self.line(&line, sink);
                line.clear();
                self.partial = line;
            }
        }
    }

    fn line<S: for<'l> Sink<'l>>(&mut self, line: &[u8], sink: &mut S) {
        feed_line(&mut self.machine, line, self.offset, sink);
        self.offset += line.len();
    }

    fn finish<S: for<'l> Sink<'l>>(&mut self, sink: &mut S) {
        if !self.partial.is_empty() {
            let line = std::mem::take(&mut self.partial);
            self.line(&line, sink);
        }
        self.machine.finish(sink);
    }
}

/// Chunk-driven parser that builds the AST as input arrives.
#[derive(Default)]
pub struct BatchParser {
    feeder: Feeder,
    tree: TreeBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.tree);
    }

    pub fn finish(mut self) -> (CreoleDoc, Vec<Diagnostic>) {
        self.feeder.finish(&mut self.tree);
        self.tree.finish()
    }
}

/// Chunk-driven parser that delivers events to a [`Handler`].
///
/// A line's events are delivered as soon as the line is complete. Memory is
/// bounded by the longest line.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    sink: EventSink<Handled<H>>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::default(),
            sink: EventSink(Handled(handler)),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    /// Parse an unterminated last line and close whatever is still open.
    pub fn finish(mut self) {
        self.feeder.finish(&mut self.sink);
    }
}

struct Handled<H>(H);

impl<'a, H: Handler<OwnedEvent>> Push<'a> for Handled<H> {
    fn push(&mut self, event: Event<'a>) {
        self.0.handle(event.into_owned());
    }
}

/// [`StreamingParser`] for a plain callback.
pub struct BatchSink<F: FnMut(OwnedEvent)>(StreamingParser<F>);

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink(StreamingParser::new(callback))
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.0.feed(chunk);
    }

    pub fn finish(self) {
        self.0.finish();
    }
}
