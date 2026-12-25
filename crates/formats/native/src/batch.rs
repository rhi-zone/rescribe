//! Chunk-fed reader.

use crate::events::{Event, EventSink, OwnedEvent};
use crate::scan::Scanner;
pub use rescribe_format_api::Handler;

/// Delivers events to a [`Handler`] while input arrives in arbitrary chunks.
///
/// Buffers only the unfinished token and a name before it; memory use is
/// otherwise proportional to nesting depth. Malformed input gives the same
/// constructs as in [`parse()`](crate::parse()), which also reports it.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    buf: Vec<u8>,
    scanner: Scanner,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            buf: Vec::new(),
            scanner: Scanner::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
        self.drain(false);
        let consumed = self.scanner.compact();
        self.buf.drain(..consumed);
    }

    pub fn finish(mut self) {
        self.drain(true);
    }

    fn drain(&mut self, eof: bool) {
        let handler = &mut self.handler;
        let mut sink = EventSink {
            buf: &self.buf,
            deliver: |event: Event<'_>| handler.handle(event.into_owned()),
        };
        while self.scanner.advance(&self.buf, eof, &mut sink) {}
    }
}
