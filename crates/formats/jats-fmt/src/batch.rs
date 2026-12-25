//! The chunk-driven readers.
//!
//! ```
//! use jats_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! p.feed(b"<article><p>Hel");
//! p.feed(b"lo</p></article>");
//! let diagnostics = p.finish();
//! assert!(diagnostics.is_empty());
//! assert_eq!(events[2], OwnedEvent::Text("Hello".into()));
//! ```

pub use rescribe_format_api::Handler;

use crate::ast::{Diagnostic, JatsDoc};
use crate::encoding::Utf16;
use crate::events::{Event, EventSink, OwnedEvent};
use crate::parse::Builder;
use crate::scan::{Scanner, Sink};

/// Input that arrives in pieces. Holds the unfinished token, and the text run it may belong to.
struct Chunks {
    scanner: Scanner,
    input: Input,
    buffer: Vec<u8>,
}

enum Input {
    /// Fewer bytes than it takes to tell.
    Start(Vec<u8>),
    Utf16(Utf16),
    /// Anything the scanner takes as it is.
    Bytes,
}

impl Chunks {
    fn new() -> Self {
        Chunks {
            input: Input::Start(Vec::new()),
            scanner: Scanner::new(),
            buffer: Vec::new(),
        }
    }

    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'a> Sink<'a>) {
        self.take(chunk, false);
        while self.scanner.step(&self.buffer, false, sink) {}
        let consumed = self.scanner.consumed();
        if consumed > 0 {
            self.buffer.drain(..consumed);
            self.scanner.discard(consumed);
        }
    }

    fn take(&mut self, chunk: &[u8], eof: bool) {
        if let Input::Start(start) = &mut self.input {
            start.extend_from_slice(chunk);
            if start.len() < 2 && !eof {
                return;
            }
            let start = std::mem::take(start);
            self.input = match self.scanner.detect_utf16(&start) {
                Some((utf16, mark)) => {
                    self.buffer.clear();
                    self.input = Input::Utf16(utf16);
                    return self.take(&start[mark..], eof);
                }
                None => Input::Bytes,
            };
            self.buffer = start;
            return;
        }
        match &mut self.input {
            Input::Utf16(utf16) => {
                self.scanner
                    .decode_utf16(utf16, chunk, eof, &mut self.buffer);
            }
            _ => self.buffer.extend_from_slice(chunk),
        }
    }

    fn finish(mut self, sink: &mut impl for<'a> Sink<'a>) -> Vec<Diagnostic> {
        self.take(&[], true);
        while self.scanner.step(&self.buffer, true, sink) {}
        self.scanner.diagnostics
    }
}

/// Builds the tree of input that arrives in chunks, split anywhere.
pub struct BatchParser {
    chunks: Chunks,
    builder: Builder,
}

impl Default for BatchParser {
    fn default() -> Self {
        BatchParser::new()
    }
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser {
            chunks: Chunks::new(),
            builder: Builder::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.feed(chunk, &mut self.builder);
    }

    pub fn finish(mut self) -> (JatsDoc, Vec<Diagnostic>) {
        let diagnostics = self.chunks.finish(&mut self.builder);
        (self.builder.finish(), diagnostics)
    }
}

/// Parses input that arrives in chunks, split anywhere, and hands each event to a handler as soon
/// as it is complete.
///
/// It keeps the unfinished token or text run, the names of the open elements, the declared
/// entities, and the diagnostics.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    chunks: Chunks,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            chunks: Chunks::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.feed(chunk, &mut forward(&mut self.handler));
    }

    /// Handle what the last chunks left unfinished, and close the elements still open.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        self.chunks.finish(&mut forward(&mut self.handler))
    }
}

fn forward<H: Handler<OwnedEvent>>(handler: &mut H) -> impl for<'a> Sink<'a> + '_ {
    EventSink(|event: Event<'_>| handler.handle(event.into_owned()))
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;
    use crate::events::EventIter;

    #[test]
    fn utf16_can_be_split_anywhere() {
        let text = "<a b='\u{1F600}'>x\u{e9}&amp;y</a>";
        let mut input = b"\xFE\xFF".to_vec();
        input.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let expected: Vec<OwnedEvent> = EventIter::new(&input).map(Event::into_owned).collect();
        assert_eq!(expected[1], Event::Text("x\u{e9}&y".into()));
        for size in 1..5 {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
            for chunk in input.chunks(size) {
                parser.feed(chunk);
            }
            assert!(parser.finish().is_empty());
            assert_eq!(events, expected);
        }
    }
}
