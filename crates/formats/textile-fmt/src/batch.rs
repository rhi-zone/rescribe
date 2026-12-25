//! Chunk-driven readers.
//!
//! [`StreamingParser`] parses as the input arrives and holds only the construct
//! being read: a paragraph, a list item, a code block, or a table, which shows
//! only at its end whether it is one.
//!
//! [`BatchParser`] and [`BatchSink`] collect chunks and parse at the end, for
//! callers that want the AST or have a `FnMut` and a small document.
//!
//! ```no_run
//! use textile_fmt::{StreamingParser, TextileEvent};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: TextileEvent<'static>| events.push(ev));
//! p.feed(b"h1. Hello\n\n");
//! p.feed(b"A paragraph.\n");
//! p.finish();
//! ```

use crate::ast::{Diagnostic, TextileDoc};
use crate::events::TextileEvent;
use crate::parse::{Line, Machine};
use crate::sink::EventSink;

pub use rescribe_format_api::Handler;

/// Collects chunks; parses them on [`finish`](BatchParser::finish).
#[derive(Default)]
pub struct BatchParser {
    buf: Vec<u8>,
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    pub fn finish(self) -> (TextileDoc, Vec<Diagnostic>) {
        crate::parse::parse_bytes(&self.buf)
    }
}

/// Parses chunks as they arrive, passing events to a [`Handler`].
pub struct StreamingParser<H: Handler<TextileEvent<'static>>> {
    handler: H,
    machine: Machine<'static>,
    sink: EventSink<'static>,
    /// The line being read, without its terminator.
    line: Vec<u8>,
    /// Offset of `line` in the input.
    start: usize,
    /// The last byte was a CR, so an LF now belongs to the same terminator.
    after_cr: bool,
}

impl<H: Handler<TextileEvent<'static>>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            machine: Machine::new(None),
            sink: EventSink::default(),
            line: Vec::new(),
            start: 0,
            after_cr: false,
        }
    }

    /// Chunks may be split anywhere, also within a character.
    pub fn feed(&mut self, mut chunk: &[u8]) {
        if self.after_cr && !chunk.is_empty() {
            self.after_cr = false;
            if chunk[0] == b'\n' {
                self.start += 1;
                chunk = &chunk[1..];
            }
        }
        while let Some(i) = chunk.iter().position(|&b| b == b'\n' || b == b'\r') {
            self.line.extend_from_slice(&chunk[..i]);
            let mut used = i + 1;
            if chunk[i] == b'\r' {
                match chunk.get(used) {
                    Some(b'\n') => used += 1,
                    Some(_) => {}
                    None => self.after_cr = true,
                }
            }
            let terminator = used - i;
            self.end_line(terminator);
            chunk = &chunk[used..];
        }
        self.line.extend_from_slice(chunk);
    }

    fn end_line(&mut self, terminator: usize) {
        let line = Line::decode(&self.line, self.start).into_owned();
        self.start += self.line.len() + terminator;
        self.line.clear();
        self.machine.line(line, &mut self.sink);
        self.deliver();
    }

    fn deliver(&mut self) {
        while let Some(event) = self.sink.queue.pop_front() {
            self.handler.handle(event);
        }
    }

    /// Parse what is left and deliver the last events.
    pub fn finish(mut self) {
        if !self.line.is_empty() {
            self.end_line(0);
        }
        self.machine.finish(&mut self.sink);
        self.deliver();
    }
}

/// Collects chunks; passes the events to a callback on
/// [`finish`](BatchSink::finish). [`StreamingParser`] does the same without
/// holding the input.
pub struct BatchSink<F: FnMut(TextileEvent<'_>)> {
    buf: Vec<u8>,
    callback: F,
}

impl<F: FnMut(TextileEvent<'_>)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            buf: Vec::new(),
            callback,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    pub fn finish(mut self) {
        for event in crate::events::events_bytes(&self.buf) {
            (self.callback)(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streamed(input: &[u8], chunk: usize) -> Vec<TextileEvent<'static>> {
        let mut out = Vec::new();
        let mut p = StreamingParser::new(|ev| out.push(ev));
        for c in input.chunks(chunk) {
            p.feed(c);
        }
        p.finish();
        out
    }

    const INPUT: &str = "\u{feff}h1. Title\r\n\r\nCaf\u{e9} with *bold* and\r\n_italic_.\n\n\
        * one\n* two\n  more\n** nested\n# other\n\nbq.. Quoted.\n\nStill quoted.\n\n\
        bc.. fn main() {\n\n}\n\np. After.\n\ntable(x). Sum\n|=. Cap\n|^.\n|_. A|_. B|\n|-.\n|1|2\nx|\n\n\
        fn1. Note.\n\n---\n\n; T\n: D\n\n- a := b\n- c := d\n\n[al]http://x.org/\r\r\"l\":al|\n|x";

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let bulk: Vec<_> = crate::events::events(INPUT).collect();
        for n in [1, 2, 3, 5, 7, 11, 64, 4096] {
            assert_eq!(bulk, streamed(INPUT.as_bytes(), n), "chunk size {n}");
        }
    }

    #[test]
    fn invalid_utf8_matches_events() {
        let input = b"a \xff\xfe *b\xc3*\n\n\xe2\x82";
        let bulk: Vec<_> = crate::events::events_bytes(input).collect();
        for n in [1, 2, 100] {
            assert_eq!(bulk, streamed(input, n));
        }
    }

    #[test]
    fn constructs_are_delivered_as_they_end() {
        for (input, text) in [("* one\n* two\n", "one"), ("|one|\n\n", "one")] {
            let mut seen = Vec::new();
            let mut p = StreamingParser::new(|ev: TextileEvent<'static>| seen.push(ev));
            p.feed(input.as_bytes());
            drop(p);
            assert!(seen.contains(&TextileEvent::Text(text.into())), "{input:?}");
        }
    }

    #[test]
    fn peak_memory_does_not_grow_with_the_document() {
        use crate::alloc_probe;

        fn peak(sections: usize) -> usize {
            let before = alloc_probe::reset_peak();
            let mut count = 0usize;
            let mut p = StreamingParser::new(|_e: TextileEvent<'static>| count += 1);
            for i in 0..sections {
                p.feed(format!("h2. Section {i}\n\nText with *bold*.\n\n* a\n* b\n\n").as_bytes());
            }
            p.finish();
            std::hint::black_box(count);
            alloc_probe::peak_since_reset(before)
        }

        let (small, large) = (peak(20), peak(2000));
        assert!(large < small * 3, "{small} -> {large} bytes");
    }
}
