//! Chunk-driven parsing.
//!
//! ```no_run
//! use djot_fmt::OwnedEvent;
//! use djot_fmt::batch::StreamingParser;
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"# Hel");
//! parser.feed(b"lo\n\nA paragraph.\n");
//! parser.finish();
//! ```

use crate::ast::{Diagnostic, DjotDoc};
use crate::block::BlockParser;
use crate::events::{EventSink, OwnedEvent};
use crate::inline::Source;
use crate::parse::next_line;

pub use rescribe_format_api::Handler;

/// Collects chunks and returns the AST of the whole document.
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

    pub fn finish(self) -> (DjotDoc, Vec<Diagnostic>) {
        crate::parse::parse(&self.buf)
    }
}

/// Parses a document that arrives in chunks, passing events to a [`Handler`].
///
/// The events are those of `events()`, however the input is divided. Input is
/// kept only while the parser can still need it: the current line, and the
/// lines of an unfinished paragraph, heading, caption or attribute block. Code,
/// tables, and containers of any length are passed on line by line.
///
/// Invalid UTF-8 is replaced with U+FFFD.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    parser: BlockParser,
    /// Bytes of the unfinished line.
    partial: Vec<u8>,
    /// Decoded lines still needed, the first at offset `base`.
    text: String,
    base: usize,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            parser: BlockParser::default(),
            partial: Vec::new(),
            text: String::new(),
            base: 0,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let mut rest = chunk;
        if rest.is_empty() {
            return;
        }
        // A CR at the end of the previous chunk may be half of a CRLF.
        if self.partial.last() == Some(&b'\r') {
            if rest[0] == b'\n' {
                self.partial.push(b'\n');
                rest = &rest[1..];
            }
            self.line();
        }
        while let Some(at) = rest.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            let len = match rest[at..] {
                [b'\r'] => break,
                [b'\r', b'\n', ..] => at + 2,
                _ => at + 1,
            };
            self.partial.extend_from_slice(&rest[..len]);
            rest = &rest[len..];
            self.line();
        }
        self.partial.extend_from_slice(rest);
    }

    /// Parse the complete line in `partial`.
    fn line(&mut self) {
        let start = self.text.len();
        self.text.push_str(&String::from_utf8_lossy(&self.partial));
        self.partial.clear();
        if let Some(mut line) = next_line(&self.text, start) {
            line.start += self.base;
            line.end += self.base;
            line.next += self.base;
            let src = Source {
                text: &self.text,
                base: self.base,
            };
            let handler = &mut self.handler;
            let mut sink = EventSink(|event: crate::Event<'_>| handler.handle(event.into_owned()));
            self.parser.line(src, line, &mut sink);
        }
        let end = self.base + self.text.len();
        let unneeded = self.parser.keep_from(end) - self.base;
        // Moving the rest down only when it is the smaller part keeps the
        // total cost linear.
        if unneeded * 2 >= self.text.len() {
            self.text.drain(..unneeded);
            self.base += unneeded;
        }
    }

    pub fn finish(mut self) {
        if !self.partial.is_empty() {
            self.line();
        }
        let src = Source {
            text: &self.text,
            base: self.base,
        };
        let handler = &mut self.handler;
        let mut sink = EventSink(|event: crate::Event<'_>| handler.handle(event.into_owned()));
        self.parser.finish(src, &mut sink);
    }
}

/// [`StreamingParser`] for a plain callback.
pub struct BatchSink<F: FnMut(OwnedEvent)> {
    inner: StreamingParser<F>,
}

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            inner: StreamingParser::new(callback),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.inner.feed(chunk);
    }

    pub fn finish(self) {
        self.inner.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let input = "# H\r\n\r\ni. a [x][r]\r\nj. b\r\n\r\n   ```\r\n   c\r\n\r\n| é |\n|---|\n\n^ cap\n\n[r]: u\r";
        let expected: Vec<OwnedEvent> = crate::events_str(input)
            .map(|event| event.into_owned())
            .collect();
        for size in 1..input.len() {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|event| events.push(event));
            for chunk in input.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, expected, "chunk size {size}");
        }
    }

    #[test]
    fn events_arrive_before_the_input_ends() {
        let events = std::cell::RefCell::new(Vec::new());
        let mut parser = StreamingParser::new(|event| events.borrow_mut().push(event));
        parser.feed(b"- ```\n  code\n");
        assert!(matches!(
            events.borrow().last(),
            Some(OwnedEvent::CodeBlockContent(_))
        ));
        parser.finish();
    }
}
