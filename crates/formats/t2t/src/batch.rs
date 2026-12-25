//! Chunk-driven parsers.
//!
//! [`StreamingParser`] parses each line as soon as it is complete. It holds the current line and,
//! inside an area (` ``` `, `"""`, `'''`, `%%%`), the lines of that area, because an area is one
//! event. [`BatchParser`] and [`BatchSink`] keep the whole input.
//!
//! ```
//! use t2t::batch::StreamingParser;
//! use t2t::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"\n= Hello =\n\nA para");
//! p.feed(b"graph.\n");
//! p.finish();
//! assert_eq!(events[2], OwnedEvent::Text("Hello".into()));
//! ```

use crate::ast::{Diagnostic, T2tDoc};
use crate::events::{Areas, Event, OwnedEvent, ToEvents};
use crate::parse::{BlockParser, next_line};

pub use rescribe_format_api::Handler;

/// Collects chunks and returns the tree on finish.
#[derive(Default)]
pub struct BatchParser {
    buf: Vec<u8>,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Parse what was fed.
    pub fn finish(self) -> (T2tDoc, Vec<Diagnostic>) {
        crate::parse::parse_bytes(&self.buf)
    }
}

/// Parses chunks as they arrive and passes events to a [`Handler`]. Diagnostics only come from
/// [`parse`](crate::parse()) and [`BatchParser`].
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    parser: BlockParser,
    /// The lines of the area that is open.
    area: String,
    /// Input that is not parsed yet: at most one incomplete line between calls.
    buf: Vec<u8>,
    /// How much of `buf` is known to have no line ending.
    searched: usize,
    /// Position of `buf` in the input.
    offset: usize,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    /// Create a parser. The handler gets `StartDocument` right away.
    pub fn new(mut handler: H) -> Self {
        handler.handle(Event::StartDocument);
        StreamingParser {
            handler,
            parser: BlockParser::default(),
            area: String::new(),
            buf: Vec::new(),
            searched: 0,
            offset: 0,
        }
    }

    /// Feed a chunk of bytes, which can end anywhere.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
        let mut start = 0;
        loop {
            let (end, next) = next_line(&self.buf, self.searched);
            // A final `\r` can be the first half of `\r\n`.
            let complete = end < self.buf.len()
                && !(self.buf[end] == b'\r' && next == self.buf.len() && next == end + 1);
            if !complete {
                self.searched = end;
                break;
            }
            self.line(start, end);
            start = next;
            self.searched = next;
        }
        self.buf.drain(..start);
        self.searched -= start;
        self.offset += start;
    }

    fn line(&mut self, start: usize, end: usize) {
        let line = String::from_utf8_lossy(&self.buf[start..end]);
        let mut sink = ToEvents {
            push: |event: Event<'_>| self.handler.handle(event.into_owned()),
            areas: Areas::Collected(&mut self.area),
        };
        self.parser
            .line(&line, self.offset + start, self.offset + end, &mut sink);
    }

    /// Parse the last line and close what is still open.
    pub fn finish(mut self) {
        if !self.buf.is_empty() {
            let (end, _) = next_line(&self.buf, self.searched);
            self.line(0, end);
        }
        let mut sink = ToEvents {
            push: |event: Event<'_>| self.handler.handle(event.into_owned()),
            areas: Areas::Collected(&mut self.area),
        };
        self.parser.finish(&mut sink);
        self.handler.handle(Event::EndDocument);
    }
}

/// Collects chunks and passes the events to a callback on finish.
pub struct BatchSink<F: FnMut(OwnedEvent)> {
    buf: Vec<u8>,
    callback: F,
}

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            buf: Vec::new(),
            callback,
        }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Parse what was fed and deliver the events.
    pub fn finish(mut self) {
        for event in crate::events::EventIter::new(&self.buf) {
            (self.callback)(event.into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &[u8] = b"Title\r\nMe\r\n\r\n%!target: html\n= One =[a]\n\nA **b** //c//\n% note\nmore.\r\
        ```\ncode\n\n```\n- item\n  - sub\n\n  text\n+ other\n\n\n|| A | B |\n| 1 || \n\n\
        : term\ndef \xff\n\n\n\t\tquote\n\tless\n--------------------\n''' x\ny\n\"\"\"\n\nr\n\"\"\"\nz\n%%%\nopen";

    fn streamed(chunk: usize) -> Vec<OwnedEvent> {
        let mut events = Vec::new();
        let mut parser = StreamingParser::new(|e| events.push(e));
        for part in INPUT.chunks(chunk) {
            parser.feed(part);
        }
        parser.finish();
        events
    }

    #[test]
    fn chunk_size_does_not_matter() {
        let expected: Vec<_> = crate::events::EventIter::new(INPUT)
            .map(Event::into_owned)
            .collect();
        for chunk in [1, 2, 3, 7, 37, INPUT.len()] {
            assert_eq!(streamed(chunk), expected, "chunks of {chunk}");
        }
    }

    #[test]
    fn events_arrive_before_finish() {
        let count = std::cell::Cell::new(0);
        let mut parser = StreamingParser::new(|_: OwnedEvent| count.set(count.get() + 1));
        parser.feed(b"\n= T =\n");
        assert_eq!(count.get(), 4);
        parser.feed(b"a\n");
        assert_eq!(count.get(), 6);
        assert!(parser.buf.is_empty());
    }

    #[test]
    fn batch_parser_equals_parse() {
        let mut parser = BatchParser::new();
        INPUT.chunks(5).for_each(|c| parser.feed(c));
        assert_eq!(parser.finish(), crate::parse::parse_bytes(INPUT));
    }
}
