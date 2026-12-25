//! Chunk-driven Fountain readers.
//!
//! [`StreamingParser`] delivers events line by line, holding a line only where
//! the one after it decides what it is. A boneyard counts as unfinished until
//! its `*/`, so one that is never closed is held until
//! [`finish`](StreamingParser::finish), when it becomes ordinary text.
//!
//! [`BatchParser`] holds all input and returns the AST.
//!
//! ```no_run
//! use fountain_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"INT. OFFICE - DAY\n\n");
//! p.feed(b"John sits down.\n");
//! p.finish();
//! ```

use crate::ast::{Diagnostic, FountainDoc};
use crate::events::{EventParser, OwnedEvent};

pub use rescribe_format_api::Handler;

/// Chunk-driven Fountain parser that returns the full AST on finish.
#[derive(Default)]
pub struct BatchParser {
    buf: Vec<u8>,
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser { buf: Vec::new() }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Finish parsing and return the AST.
    pub fn finish(self) -> (FountainDoc, Vec<Diagnostic>) {
        crate::parse::parse(&String::from_utf8_lossy(&self.buf))
    }
}

/// Chunked streaming Fountain parser that delivers events to a [`Handler`].
///
/// It doesn't report diagnostics; [`parse`](crate::parse()) does.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    parser: EventParser,
    /// Decoded input from the start of the unfinished line.
    buf: String,
    /// The start of a UTF-8 sequence split across chunks.
    partial: Vec<u8>,
}

/// A [`StreamingParser`] with a closure as its handler.
pub type BatchSink<F> = StreamingParser<F>;

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            parser: EventParser::new(),
            buf: String::new(),
            partial: Vec::new(),
        }
    }

    /// Feed a chunk of input bytes, delivering the events it completes.
    pub fn feed(&mut self, chunk: &[u8]) {
        if self.partial.is_empty() {
            self.decode(chunk);
        } else {
            let mut bytes = std::mem::take(&mut self.partial);
            bytes.extend_from_slice(chunk);
            self.decode(&bytes);
        }
        self.advance(false);
        let done = self.parser.blocks.needed_from();
        if done > 0 {
            self.buf.drain(..done);
            self.parser.blocks.rebase(done);
        }
    }

    /// Deliver the remaining events.
    pub fn finish(mut self) {
        if !self.partial.is_empty() {
            self.buf.push(char::REPLACEMENT_CHARACTER);
        }
        self.advance(true);
    }

    fn advance(&mut self, eof: bool) {
        let handler = &mut self.handler;
        while self.parser.step(&self.buf, eof, &mut |event| {
            handler.handle(event.into_owned())
        }) {}
    }

    /// Append `bytes` to the buffer, replacing invalid sequences the way
    /// [`String::from_utf8_lossy`] does.
    fn decode(&mut self, mut bytes: &[u8]) {
        loop {
            let error = match std::str::from_utf8(bytes) {
                Ok(text) => {
                    self.buf.push_str(text);
                    return;
                }
                Err(error) => error,
            };
            let (valid, rest) = bytes.split_at(error.valid_up_to());
            if let Ok(text) = std::str::from_utf8(valid) {
                self.buf.push_str(text);
            }
            let Some(invalid) = error.error_len() else {
                self.partial = rest.to_vec();
                return;
            };
            self.buf.push(char::REPLACEMENT_CHARACTER);
            bytes = &rest[invalid..];
        }
    }
}
