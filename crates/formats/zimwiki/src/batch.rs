//! Chunk-driven parsing: input arrives in pieces of any size.
//!
//! ```no_run
//! use zimwiki::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"====== Hello ======\n\n");
//! p.feed(b"A paragraph.\n");
//! p.finish();
//! ```
//!
//! Input is held until its meaning is certain: to the end of a line, to the
//! next line that isn't blank where a table may start, and to the closing line
//! of a `'''` or `{{{` block. Zim reads a block that is never closed as text, so
//! an opening line without a closing one holds the rest of the input.

pub use rescribe_format_api::Handler;

use crate::ast::{Diagnostic, ZimwikiDoc};
use crate::block::{Blocks, Unit, Window};
use crate::events::{OpenBlocks, OwnedEvent};
use crate::parse::TreeBuilder;

/// Input that hasn't been parsed yet, and the parser that will.
#[derive(Default)]
struct Feed {
    buffer: Vec<u8>,
    /// Input offset of the start of `buffer`.
    base: usize,
    /// Length of the complete lines in `buffer`.
    complete: usize,
    blocks: Blocks,
}

impl Feed {
    fn feed(&mut self, chunk: &[u8], unit: impl FnMut(Unit<'_>)) {
        if let Some(newline) = chunk.iter().rposition(|&b| b == b'\n') {
            self.complete = self.buffer.len() + newline + 1;
            self.buffer.extend_from_slice(chunk);
            self.advance(false, unit);
        } else {
            self.buffer.extend_from_slice(chunk);
        }
    }

    fn advance(&mut self, is_last: bool, mut unit: impl FnMut(Unit<'_>)) {
        let len = if is_last {
            self.buffer.len()
        } else {
            self.complete
        };
        let window = Window {
            bytes: &self.buffer[..len],
            base: self.base,
            is_last,
        };
        while let Some(next) = self.blocks.next(window) {
            unit(next);
        }
        let read = self.blocks.position() - self.base;
        self.buffer.drain(..read);
        self.base += read;
        self.complete -= read.min(self.complete);
    }
}

/// Chunk-driven ZimWiki parser that returns the full AST on finish.
#[derive(Default)]
pub struct BatchParser {
    feed: Feed,
    tree: TreeBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feed.feed(chunk, |unit| self.tree.unit(unit));
    }

    /// Finish parsing and return the AST.
    pub fn finish(mut self) -> (ZimwikiDoc, Vec<Diagnostic>) {
        self.feed.advance(true, |unit| self.tree.unit(unit));
        let len = self.feed.base;
        self.tree.finish(len, self.feed.blocks.diagnostics)
    }
}

/// Chunk-driven ZimWiki parser that delivers events to a [`Handler`] as soon
/// as they are certain.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    feed: Feed,
    open: OpenBlocks,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            feed: Feed::default(),
            open: OpenBlocks::default(),
        }
    }

    /// Feed a chunk of bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feed.feed(chunk, |unit| {
            self.open
                .unit(unit, &mut |event| self.handler.handle(event.into_owned()));
        });
        // Only `parse` and `BatchParser` report diagnostics.
        self.feed.blocks.diagnostics.clear();
    }

    /// Parse the remaining input and deliver the final events.
    pub fn finish(mut self) {
        self.feed.advance(true, |unit| {
            self.open
                .unit(unit, &mut |event| self.handler.handle(event.into_owned()));
        });
        self.open
            .close(&mut |event| self.handler.handle(event.into_owned()));
    }
}

/// [`StreamingParser`] with a closure as its handler.
pub type BatchSink<F> = StreamingParser<F>;
