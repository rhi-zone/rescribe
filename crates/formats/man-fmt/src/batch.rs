//! Parsers for input that arrives in chunks.
//!
//! Both hold the unfinished input line and the open constructs.
//! [`StreamingParser`] passes events to a [`Handler`]; [`BatchParser`] builds
//! the AST as it goes.
//!
//! ```no_run
//! use man_fmt::{OwnedManEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|event: OwnedManEvent| events.push(event));
//! p.feed(b".SH NA");
//! p.feed(b"ME\ntest\n");
//! p.finish();
//! ```

use crate::ast::{Diagnostic, ManDoc};
use crate::events::{ManEvent, OwnedManEvent};
use crate::parse::{LineScanner, Machine};
use crate::sink::{EventSink, Push, Sink};
use crate::tree::TreeBuilder;
pub use rescribe_format_api::Handler;

/// Drives a [`Machine`] from chunks.
#[derive(Default)]
struct Feeder {
    buf: Vec<u8>,
    /// Offset of `buf` in the input.
    offset: usize,
    lines: LineScanner,
    machine: Machine,
}

impl Feeder {
    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'l> Sink<'l>) {
        self.buf.extend_from_slice(chunk);
        self.run(false, sink);
        let consumed = self.lines.consumed();
        self.buf.drain(..consumed);
        self.lines.shift(consumed);
        self.offset += consumed;
    }

    fn run(&mut self, end: bool, sink: &mut impl for<'l> Sink<'l>) {
        while let Some(line) = self.lines.next_line(&self.buf, end) {
            let offset = self.offset + line.start;
            self.machine.feed_line(&self.buf[line], offset, sink);
        }
    }

    /// Returns the length of the input.
    fn finish(&mut self, sink: &mut impl for<'l> Sink<'l>) -> usize {
        self.run(true, sink);
        self.machine.finish(sink);
        self.offset + self.buf.len()
    }
}

/// Chunk-driven parser that returns the AST.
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

    pub fn finish(mut self) -> (ManDoc, Vec<Diagnostic>) {
        let len = self.feeder.finish(&mut self.tree);
        (self.tree.into_doc(len), self.feeder.machine.diagnostics)
    }
}

struct Forward<H>(H);

impl<'l, H: Handler<OwnedManEvent>> Push<'l> for Forward<H> {
    fn push(&mut self, event: ManEvent<'l>) {
        self.0.handle(event.into_owned());
    }
}

/// Chunk-driven parser that calls a [`Handler`] with the events of each line as
/// soon as the line is complete.
pub struct StreamingParser<H: Handler<OwnedManEvent>> {
    feeder: Feeder,
    sink: EventSink<Forward<H>>,
}

impl<H: Handler<OwnedManEvent>> StreamingParser<H> {
    pub fn new(mut handler: H) -> Self {
        handler.handle(ManEvent::StartDocument);
        StreamingParser {
            feeder: Feeder::default(),
            sink: EventSink(Forward(handler)),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    /// The diagnostics since the last call. They accumulate until taken.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.feeder.machine.diagnostics)
    }

    /// Returns the diagnostics not taken yet.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        self.feeder.finish(&mut self.sink);
        self.sink.0.0.handle(ManEvent::EndDocument);
        self.take_diagnostics()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &[u8] =
        b".\\\" c\n.TH T 1\n.SH NAME\na \\fBb\nc\\fR d\\\ne\n.TP\n.B x\ny\n\n.nf\nq\n\nr\n.fi\n";

    #[test]
    fn chunks_make_no_difference() {
        let whole: Vec<_> = crate::events::events(INPUT)
            .map(ManEvent::into_owned)
            .collect();
        for size in 1..INPUT.len() {
            let mut events = Vec::new();
            let mut p = StreamingParser::new(|event| events.push(event));
            INPUT.chunks(size).for_each(|chunk| p.feed(chunk));
            p.finish();
            assert_eq!(events, whole, "chunk size {size}");
        }
    }

    #[test]
    fn batch_parser_matches_parse() {
        let mut p = BatchParser::new();
        INPUT.chunks(3).for_each(|chunk| p.feed(chunk));
        assert_eq!(p.finish(), crate::parse::parse_bytes(INPUT));
    }

    #[test]
    fn events_arrive_before_the_end() {
        let count = std::cell::Cell::new(0);
        let mut p = StreamingParser::new(|_| count.set(count.get() + 1));
        p.feed(b".SH NAME\nunfin");
        assert_eq!(count.get(), 4);
        p.feed(b"ished\n");
        assert_eq!(count.get(), 6);
        p.finish();
    }
}
