//! Chunk-driven parsing.
//!
//! ```
//! use haddock_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! p.feed(b"= Hel");
//! p.feed(b"lo\nA paragraph.\n");
//! p.finish();
//! assert_eq!(events[0], OwnedEvent::StartHeading { level: 1 });
//! ```

use crate::ast::{Diagnostic, HaddockDoc, Span};
use crate::block::Machine;
use crate::events::OwnedEvent;
use crate::expand::Expander;
use crate::source::{Src, trim_cr};

pub use rescribe_format_api::Handler;

/// Collects chunks and parses them into an AST at the end.
///
/// The input is kept in memory. Use [`StreamingParser`] to avoid that.
#[derive(Default)]
pub struct BatchParser {
    buf: Vec<u8>,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    pub fn finish(self) -> (HaddockDoc, Vec<Diagnostic>) {
        crate::parse::parse_bytes(&self.buf)
    }
}

/// Delivers events to a [`Handler`] as soon as the block they belong to is
/// complete, and holds only the source of unfinished blocks.
///
/// Invalid UTF-8 is replaced by U+FFFD.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    machine: Machine,
    /// Bytes of an incomplete line.
    partial: Vec<u8>,
    /// Source from offset `base` on, in complete lines.
    text: String,
    base: usize,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            machine: Machine::new(),
            partial: Vec::new(),
            text: String::new(),
            base: 0,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        for piece in chunk.split_inclusive(|&b| b == b'\n') {
            let Some(line) = piece.strip_suffix(b"\n") else {
                self.partial.extend_from_slice(piece);
                return;
            };
            if self.partial.is_empty() {
                self.line(line);
            } else {
                let mut partial = std::mem::take(&mut self.partial);
                partial.extend_from_slice(line);
                self.line(&partial);
                partial.clear();
                self.partial = partial;
            }
        }
    }

    pub fn finish(self) {
        self.finish_with_diagnostics();
    }

    /// Like [`finish`](Self::finish). Spans refer to the input after invalid UTF-8
    /// was replaced.
    pub fn finish_with_diagnostics(mut self) -> Vec<Diagnostic> {
        let partial = std::mem::take(&mut self.partial);
        if !partial.is_empty() {
            self.line(&partial);
        }
        self.machine.finish(Src {
            text: &self.text,
            base: self.base,
        });
        self.deliver();
        self.machine.diagnostics
    }

    fn line(&mut self, line: &[u8]) {
        let start = self.base + self.text.len();
        let line = String::from_utf8_lossy(line);
        self.text.push_str(&line);
        self.text.push('\n');
        let src = Src {
            text: &self.text,
            base: self.base,
        };
        let line = Span::new(start, start + trim_cr(&line).len());
        self.machine.line(src, line);
        self.deliver();
        self.compact();
    }

    fn deliver(&mut self) {
        let src = Src {
            text: &self.text,
            base: self.base,
        };
        let mut expander = Expander::default();
        while let Some(tok) = self.machine.out.pop_front() {
            expander.push(src, tok);
            while let Some(event) = expander.next() {
                self.handler.handle(event.into_owned());
            }
        }
    }

    /// Drop source that is no longer needed. Waiting until that is half of the
    /// buffer keeps the total cost linear.
    fn compact(&mut self) {
        let end = self.base + self.text.len();
        let keep = self.machine.retained_from().unwrap_or(end);
        let unused = keep - self.base;
        if unused * 2 >= self.text.len() {
            self.text.drain(..unused);
            self.base = keep;
        }
    }
}

/// [`StreamingParser`] for a closure.
pub struct BatchSink<F: FnMut(OwnedEvent)> {
    parser: StreamingParser<F>,
}

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            parser: StreamingParser::new(callback),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.parser.feed(chunk);
    }

    pub fn finish(self) {
        self.parser.finish();
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    const INPUT: &str = "= T\r\ntext\n\n* a\n\n    @\n    x\n\n    @\n\n* b\n\n@\nopen\n\n\
        [l]\n(u) é\n\n+--+\n|a |\n+--+\n>>> e\n r\n[t]: d";

    fn chunked(input: &[u8], size: usize) -> Vec<OwnedEvent> {
        let mut events = Vec::new();
        let mut parser = StreamingParser::new(|event| events.push(event));
        for chunk in input.chunks(size) {
            parser.feed(chunk);
        }
        parser.finish();
        events
    }

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let expected: Vec<_> = crate::events(INPUT).map(|e| e.into_owned()).collect();
        for size in 1..INPUT.len() {
            assert_eq!(chunked(INPUT.as_bytes(), size), expected, "size {size}");
        }
    }

    #[test]
    fn events_arrive_before_the_end() {
        let count = std::cell::Cell::new(0);
        let mut parser = StreamingParser::new(|_: OwnedEvent| count.set(count.get() + 1));
        parser.feed(b"= Title\nText\n\n");
        assert_eq!(count.get(), 6);
        assert_eq!(parser.text, "");
        parser.finish();
    }

    #[test]
    fn diagnostics_are_those_of_parse() {
        let mut parser = StreamingParser::new(|_: OwnedEvent| {});
        parser.feed(INPUT.as_bytes());
        let expected = crate::parse(INPUT).1;
        assert_eq!(parser.finish_with_diagnostics(), expected);
        let mut events = crate::events(INPUT);
        while events.next().is_some() {}
        assert_eq!(events.diagnostics(), expected);
        assert!(!expected.is_empty());
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let events = chunked(b"a\xffb\n", 1);
        assert_eq!(events[1], OwnedEvent::Text("a\u{fffd}b".into()));
    }

    #[test]
    fn batch_parser_builds_the_tree() {
        let mut parser = BatchParser::new();
        for byte in INPUT.as_bytes() {
            parser.feed(std::slice::from_ref(byte));
        }
        assert_eq!(parser.finish(), crate::parse(INPUT));
    }
}
