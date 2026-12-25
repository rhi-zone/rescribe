//! Parsing input that arrives in chunks.

pub use rescribe_format_api::Handler;

use crate::ast::{Diagnostic, MuseDoc};
use crate::events::{EventSink, MuseEvent, OwnedMuseEvent};
use crate::machine::{Machine, Window};
use crate::parse::TreeBuilder;
use crate::sink::Sink;

/// Feeds chunks to the parser line by line. Keeps only the unfinished line and
/// the source of the unfinished paragraph, table or uninterpreted block.
#[derive(Default)]
struct Feeder {
    buffer: Vec<u8>,
    /// Input position of the start of `buffer`.
    base: usize,
    /// Input position of the start of the unfinished line.
    line: usize,
    /// Input position up to which there is no line break left to find.
    searched: usize,
    machine: Machine,
}

impl Feeder {
    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'a> Sink<'a>) {
        self.machine.start(sink);
        self.buffer.extend_from_slice(chunk);
        let window = Window {
            bytes: &self.buffer,
            base: self.base,
        };
        let end = self.base + self.buffer.len();
        while let Some(len) = window
            .get(self.searched, end)
            .iter()
            .position(|&b| b == b'\n')
        {
            let line_end = self.searched + len;
            self.machine.line(window, self.line, line_end, sink);
            self.line = line_end + 1;
            self.searched = self.line;
        }
        self.searched = end;
        let keep = self.machine.needs().map_or(self.line, |n| n.min(self.line));
        let unused = keep - self.base;
        // Moving the rest down only once half is unused keeps this linear.
        if unused > self.buffer.len() / 2 {
            self.buffer.drain(..unused);
            self.base = keep;
        }
    }

    fn finish(mut self, sink: &mut impl for<'a> Sink<'a>) {
        self.machine.start(sink);
        let window = Window {
            bytes: &self.buffer,
            base: self.base,
        };
        let end = self.base + self.buffer.len();
        if self.line < end {
            self.machine.line(window, self.line, end, sink);
        }
        self.machine.finish(window, end, sink);
    }
}

struct Forward<H>(H);

impl<'a, H: Handler<OwnedMuseEvent>> EventSink<'a> for Forward<H> {
    fn event(&mut self, event: MuseEvent<'a>) {
        self.0.handle(event.into_owned());
    }
}

/// Calls a handler with each event as soon as its construct is complete.
///
/// Memory use is bounded by the largest paragraph, table or uninterpreted
/// block (such as `<example>`) and the nesting depth.
pub struct StreamingParser<H: Handler<OwnedMuseEvent>> {
    feeder: Feeder,
    sink: Forward<H>,
}

impl<H: Handler<OwnedMuseEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::default(),
            sink: Forward(handler),
        }
    }

    /// Chunks may be split anywhere, including inside a UTF-8 sequence.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    pub fn finish(mut self) {
        self.feeder.finish(&mut self.sink);
    }
}

/// Builds a [`MuseDoc`] from chunks, without holding all of the source.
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

    pub fn finish(mut self) -> (MuseDoc, Vec<Diagnostic>) {
        self.feeder.finish(&mut self.tree);
        self.tree.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::events;

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let input = "#title T\n\n* Héading\nmore\n\n - a *b\n   c*\n\n   d\n - e\n\n\
                     <verse>\n x\n\n  y\n</verse>\n\n| a | b |\n| c | d |\n\n\
                     <example>\n  code\r\n</example>\n\n[1] note\n\n    more\n"
            .as_bytes();
        let expected: Vec<_> = events(input).collect();
        for size in 1..=input.len() {
            let mut got = Vec::new();
            let mut parser = StreamingParser::new(|e| got.push(e));
            for chunk in input.chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(got, expected, "chunk size {size}");
        }
    }

    #[test]
    fn keeps_only_the_unfinished_construct() {
        let mut parser = StreamingParser::new(|_| {});
        for _ in 0..1000 {
            parser.feed(b"Some *text* here.\n\n - item\n\n<quote>\nquoted\n</quote>\n\n");
            assert!(parser.feeder.buffer.len() < 200);
        }
        parser.finish();
    }
}
