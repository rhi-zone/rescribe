//! Chunk-driven readers.
//!
//! ```
//! use twiki::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"---+ Hel");
//! parser.feed(b"lo\n\nA paragraph.\n");
//! parser.finish();
//! assert_eq!(events.len(), 6);
//! ```

use crate::ast::{Diagnostic, TwikiDoc};
use crate::block::Machine;
use crate::events::{Event, EventSink, OwnedEvent};
use crate::parse::Builder;
use crate::sink::{Sink, Src};

pub use rescribe_format_api::Handler;

/// Consumed input is discarded once there is this much of it, so that the cost of moving the
/// rest is spread over many bytes.
const COMPACT_AT: usize = 4096;

/// The input from the start of the unfinished construct on.
#[derive(Default)]
struct Feeder {
    buf: Vec<u8>,
    base: usize,
    machine: Machine,
}

impl Feeder {
    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'a> Sink<'a>) {
        self.buf.extend_from_slice(chunk);
        self.run(false, sink);
        let consumed = self.machine.keep_from() - self.base;
        if consumed >= COMPACT_AT && consumed * 2 >= self.buf.len() {
            self.buf.drain(..consumed);
            self.base += consumed;
        }
    }

    fn run(&mut self, eof: bool, sink: &mut impl for<'a> Sink<'a>) {
        let src = Src {
            buf: &self.buf,
            base: self.base,
        };
        while self.machine.step(src, eof, sink) {}
    }

    /// Returns the length of the whole input.
    fn finish(mut self, sink: &mut impl for<'a> Sink<'a>) -> usize {
        self.run(true, sink);
        self.base + self.buf.len()
    }
}

/// Chunk-driven parser that returns the AST.
#[derive(Default)]
pub struct BatchParser {
    feeder: Feeder,
    builder: Builder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.builder);
    }

    pub fn finish(mut self) -> (TwikiDoc, Vec<Diagnostic>) {
        let len = self.feeder.finish(&mut self.builder);
        self.builder.finish(len)
    }
}

struct Forward<H>(H);

impl<'a, H: Handler<OwnedEvent>> EventSink<'a> for Forward<H> {
    fn event(&mut self, event: Event<'a>) {
        self.0.handle(event.into_owned());
    }
}

/// Chunk-driven parser that delivers each event to a [`Handler`] as soon as it is certain.
///
/// Holds the paragraph, list item, table row, comment or raw element being read, and nothing
/// before it. A variable that is never closed makes it hold up to 64 KiB more.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    sink: Forward<H>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::default(),
            sink: Forward(handler),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    pub fn finish(mut self) {
        self.feeder.finish(&mut self.sink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = "---+ H\u{e9}ad\r\n%SEARCH{\n\"x\"\n}% and\nmore\n\n<verbatim>\na\n\nb\n</verbatim>\n\
        <blockquote>\n   * a\n      1. b\n     c\n   $ t: d\n</blockquote> tail\n%A{ | b\n| c |\n\n<!-- x\n\ny -->\n";

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let whole: Vec<_> = crate::events(INPUT.as_bytes()).collect();
        for size in 1..20 {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in INPUT.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(streamed, whole, "chunks of {size}");
        }
    }

    #[test]
    fn batch_parser_equals_parse() {
        let mut parser = BatchParser::new();
        for chunk in INPUT.as_bytes().chunks(3) {
            parser.feed(chunk);
        }
        assert_eq!(parser.finish(), crate::parse::parse(INPUT));
    }

    #[test]
    fn consumed_input_is_released() {
        let mut parser = StreamingParser::new(|_: OwnedEvent| {});
        for _ in 0..10_000 {
            parser.feed(b"A paragraph of text.\n\n");
        }
        assert!(parser.feeder.buf.capacity() < 64 * 1024);
    }
}
