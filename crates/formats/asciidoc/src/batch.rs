//! Chunk-driven parsing.
//!
//! ```
//! use asciidoc::batch::StreamingParser;
//! use asciidoc::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"== Hel");
//! parser.feed(b"lo\n\nA paragraph.\n");
//! parser.finish();
//! ```

use crate::ast::{AsciiDoc, Diagnostic, Span};
use crate::block::{Machine, Src};
use crate::events::{Event, OwnedEvent};
use crate::parse::invalid_utf8;
use crate::sink::{Events, Rebased, Sink, Target};
use crate::source::{SpanMap, decode};
use crate::tree::Builder;

pub use rescribe_format_api::Handler;

/// Splits chunks into lines for the block parser and keeps the source text it
/// still needs.
struct Feeder {
    machine: Machine,
    /// Input after the last newline.
    partial: Vec<u8>,
    /// Decoded text from position `base` on.
    window: String,
    base: usize,
    /// Number of input bytes in complete lines.
    consumed: usize,
    map: SpanMap,
    /// Number of diagnostics whose spans refer to the input.
    mapped: usize,
}

/// Compact the window once this much of it is no longer needed.
const COMPACT: usize = 8192;

impl Feeder {
    fn new() -> Self {
        Feeder {
            machine: Machine::new(),
            partial: Vec::new(),
            window: String::new(),
            base: 0,
            consumed: 0,
            map: SpanMap::default(),
            mapped: 0,
        }
    }

    fn feed<S: for<'w> Sink<'w>>(&mut self, mut chunk: &[u8], sink: &mut S) {
        while let Some(newline) = chunk.iter().position(|&b| b == b'\n') {
            let (line, rest) = chunk.split_at(newline + 1);
            chunk = rest;
            if self.partial.is_empty() {
                self.line(line, sink);
            } else {
                let mut whole = std::mem::take(&mut self.partial);
                whole.extend_from_slice(line);
                self.line(&whole, sink);
                whole.clear();
                self.partial = whole;
            }
        }
        self.partial.extend_from_slice(chunk);
    }

    /// Process a line, which ends with a newline unless it is the last one.
    fn line<S: for<'w> Sink<'w>>(&mut self, line: &[u8], sink: &mut S) {
        let start = self.base + self.window.len();
        let text = decode(line, start, self.consumed, &mut self.map);
        self.window.push_str(&text);
        self.consumed += line.len();
        let next = self.base + self.window.len();
        let end = if line.ends_with(b"\n") {
            next - 1
        } else {
            next
        };
        let src = Src {
            text: &self.window,
            base: self.base,
        };
        let mut out = Rebased {
            inner: sink,
            map: &self.map,
        };
        self.machine.line(src, start, end, &mut out);
        self.map_diagnostics();
        let needed = self.machine.needed_from().unwrap_or(next).min(next);
        let unused = needed - self.base;
        if unused >= COMPACT && unused >= self.window.len() / 2 {
            self.window.drain(..unused);
            self.base = needed;
        }
    }

    fn map_diagnostics(&mut self) {
        for diagnostic in &mut self.machine.diagnostics[self.mapped..] {
            diagnostic.span = self.map.span(diagnostic.span);
        }
        self.mapped = self.machine.diagnostics.len();
    }

    /// Returns the span of the document and the diagnostics.
    fn finish<S: for<'w> Sink<'w>>(mut self, sink: &mut S) -> (Span, Vec<Diagnostic>) {
        if !self.partial.is_empty() {
            let line = std::mem::take(&mut self.partial);
            self.line(&line, sink);
        }
        let src = Src {
            text: &self.window,
            base: self.base,
        };
        let mut out = Rebased {
            inner: sink,
            map: &self.map,
        };
        self.machine.finish(src, &mut out);
        self.map_diagnostics();
        let mut diagnostics = self.machine.diagnostics;
        if !self.map.is_identity() {
            diagnostics.insert(0, invalid_utf8(self.consumed));
        }
        (Span::new(0, self.consumed), diagnostics)
    }
}

/// Chunk-driven parser that returns the tree.
pub struct BatchParser {
    feeder: Feeder,
    builder: Builder,
}

impl Default for BatchParser {
    fn default() -> Self {
        Self::new()
    }
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser {
            feeder: Feeder::new(),
            builder: Builder::default(),
        }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.builder);
    }

    /// Finish parsing and return the tree.
    pub fn finish(self) -> (AsciiDoc, Vec<Diagnostic>) {
        let mut builder = self.builder;
        let (span, diagnostics) = self.feeder.finish(&mut builder);
        (builder.finish(span), diagnostics)
    }
}

struct Handled<H>(H);

impl<H: Handler<OwnedEvent>> Target<'_> for Handled<H> {
    fn event(&mut self, event: Event<'_>, _span: Span) {
        self.0.handle(event.into_owned());
    }
}

/// Chunk-driven parser that passes events to a [`Handler`] as soon as they are
/// complete.
///
/// It holds the open containers and the unfinished paragraph, verbatim block
/// or table row, and the document attributes defined so far, which later
/// references need.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    events: Events<Handled<H>>,
    feeder: Feeder,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    /// Create a parser; this sends `StartDocument`.
    pub fn new(mut handler: H) -> Self {
        handler.handle(OwnedEvent::StartDocument);
        StreamingParser {
            events: Events::new(Handled(handler)),
            feeder: Feeder::new(),
        }
    }

    /// Feed a chunk of bytes. Chunks may end anywhere, even inside a character.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.events);
    }

    /// Remove and return the problems found so far. Without this they are kept
    /// for [`finish`](Self::finish).
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        self.feeder.mapped = 0;
        std::mem::take(&mut self.feeder.machine.diagnostics)
    }

    /// Process the rest of the input, send the final events and return the
    /// problems found.
    pub fn finish(self) -> Vec<Diagnostic> {
        let mut events = self.events;
        let (_, diagnostics) = self.feeder.finish(&mut events);
        events.target.0.handle(OwnedEvent::EndDocument);
        diagnostics
    }
}

/// Former name of [`StreamingParser`].
pub type BatchSink<F> = StreamingParser<F>;

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = "= T\nA B <a@b.org>\n:x: y\n\n== H *b*\n\nOne {x}\ntwo.\n\n\
        * a\n** b\n+\n----\ncode\n----\n* c\n\nterm:: desc\n\n[NOTE]\n====\nn\u{e9}\n====\n\n\
        |===\n|a |b\n\n|c |d\n|===\n";

    fn streamed(input: &[u8], size: usize) -> Vec<OwnedEvent> {
        let mut events = Vec::new();
        let mut parser = StreamingParser::new(|event| events.push(event));
        for chunk in input.chunks(size) {
            parser.feed(chunk);
        }
        parser.finish();
        events
    }

    #[test]
    fn events_do_not_depend_on_chunks() {
        let expected: Vec<OwnedEvent> = crate::events_str(INPUT).map(Event::into_owned).collect();
        for size in [1, 2, 7, INPUT.len()] {
            assert_eq!(
                streamed(INPUT.as_bytes(), size),
                expected,
                "chunks of {size}"
            );
        }
    }

    #[test]
    fn batch_parser_equals_parse() {
        for input in [INPUT.as_bytes(), b"a \xff*b*\xf0\x9f\n\nc\n"] {
            let mut parser = BatchParser::new();
            for chunk in input.chunks(3) {
                parser.feed(chunk);
            }
            assert_eq!(parser.finish(), crate::parse::parse(input));
        }
    }
}
