//! Chunk-fed reader.

use crate::ast::Delimiter;
use crate::events::{OwnedEvent, next_event};
use crate::scan::Scanner;
pub use rescribe_format_api::Handler;

/// Delivers events to a [`Handler`] while input arrives in arbitrary chunks.
///
/// Buffers only the unfinished field. A quote that is never closed makes the
/// rest of the input one field, which is then buffered whole.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    buf: Vec<u8>,
    delimiter: Delimiter,
    scanner: Scanner,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        Self::with_delimiter(handler, Delimiter::COMMA)
    }

    pub fn with_delimiter(handler: H, delimiter: Delimiter) -> Self {
        StreamingParser {
            handler,
            buf: Vec::new(),
            delimiter,
            scanner: Scanner::new(delimiter),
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
        while let Some(event) = next_event(&mut self.scanner, &self.buf, eof, self.delimiter) {
            self.handler.handle(event.into_owned());
        }
    }
}
