//! Parsers for input that arrives in chunks.
//!
//! ```
//! use xwiki::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"= Hello =\n\nA para");
//! parser.feed(b"graph.\n");
//! parser.finish();
//! ```

use crate::ast::{Diagnostic, XwikiDoc};
use crate::events::{Event, OwnedEvent, ToEvents};
use crate::lexer::Src;
use crate::machine::{Machine, Mode, Sink, Step};
use crate::parse::TreeBuilder;

pub use rescribe_format_api::Handler;

/// Runs the parser over a window holding only the input it still needs.
struct Feeder {
    machine: Machine,
    /// Input from offset `base` on.
    buf: Vec<u8>,
    base: usize,
    /// Don't resume before the window ends at this offset. The unfinished token
    /// is rescanned from its start, so waiting for its length to double keeps
    /// the total time linear however small the chunks are.
    resume_at: usize,
}

impl Feeder {
    fn new() -> Self {
        Feeder {
            machine: Machine::new(Mode::Document),
            buf: Vec::new(),
            base: 0,
            resume_at: 0,
        }
    }

    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'a> Sink<'a>) {
        self.buf.extend_from_slice(chunk);
        let end = self.base + self.buf.len();
        if end < self.resume_at {
            return;
        }
        let src = Src::window(&self.buf, self.base, false);
        while let Step::Continue = self.machine.step(src, sink) {}
        self.resume_at = end + (end - self.machine.position()).max(1);
        let needed = self.machine.needed_from();
        self.buf.drain(..needed - self.base);
        self.base = needed;
    }

    /// Returns the length of the input.
    fn finish(&mut self, sink: &mut impl for<'a> Sink<'a>) -> usize {
        let src = Src::window(&self.buf, self.base, true);
        while let Step::Continue = self.machine.step(src, sink) {}
        src.end()
    }
}

/// Parser for input of any size: events reach the handler as soon as their
/// token is complete.
///
/// Memory is proportional to the nesting depth plus the largest token. Tokens
/// that XWiki lets span lines are links, parameters, and the content of macros
/// and `{{{ }}}`; one that is never closed is held until [`finish`], as only
/// then is it known to be unclosed.
///
/// [`finish`]: StreamingParser::finish
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    handler: H,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::new(),
            handler,
        }
    }

    /// Drops the diagnostics of the previous call; see
    /// [`diagnostics`](Self::diagnostics).
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.machine.diagnostics.clear();
        let handler = &mut self.handler;
        let mut sink = ToEvents(|event: Event<'_>| handler.handle(event.into_owned()));
        self.feeder.feed(chunk, &mut sink);
    }

    /// The problems found by the last call of [`feed`](Self::feed).
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.feeder.machine.diagnostics
    }

    pub fn finish(self) {
        self.finish_with_diagnostics();
    }

    /// Like [`finish`](Self::finish), returning the problems that show at the
    /// end of the input, such as constructs that were never closed.
    pub fn finish_with_diagnostics(mut self) -> Vec<Diagnostic> {
        self.feeder.machine.diagnostics.clear();
        let handler = &mut self.handler;
        let mut sink = ToEvents(|event: Event<'_>| handler.handle(event.into_owned()));
        self.feeder.finish(&mut sink);
        self.feeder.machine.diagnostics
    }
}

/// A [`StreamingParser`] whose handler is a closure.
pub type BatchSink<F> = StreamingParser<F>;

/// Builds the AST from chunks, without holding the source as a whole.
pub struct BatchParser {
    feeder: Feeder,
    builder: TreeBuilder,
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
            builder: TreeBuilder::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.builder);
    }

    pub fn finish(mut self) -> (XwikiDoc, Vec<Diagnostic>) {
        let len = self.feeder.finish(&mut self.builder);
        (self.builder.finish(len), self.feeder.machine.diagnostics)
    }
}
