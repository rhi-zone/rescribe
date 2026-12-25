//! Parsing input that arrives in chunks.

use crate::ast::{Diagnostic, DokuwikiDoc, Span};
use crate::events::{Event, OpenEvent, OwnedEvent, Queue};
use crate::machine::{Machine, State};
pub use rescribe_format_api::Handler;

/// Collects chunks and returns the AST on finish. The input is held until then; use
/// [`StreamingParser`] to process it incrementally.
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

    /// Finish parsing and return the AST.
    pub fn finish(self) -> (DokuwikiDoc, Vec<Diagnostic>) {
        crate::parse::parse_bytes(&self.buf)
    }
}

/// Chunked parser that delivers events to a [`Handler`] as soon as the construct they belong to
/// is complete. The events don't depend on how the input is divided into chunks.
///
/// It holds only the unfinished construct: a paragraph, list item, table row, code block or run
/// of quote lines. An opener whose closer may be anywhere in the document (`((`, `[[`, `{{`,
/// `%%`, `<nowiki>`, `<code>`, `<file>`, `<html>`, `<php>`) is only known to be text when the
/// document ends, so from an unclosed one on, the input is held until [`Self::finish`].
///
/// It reports no diagnostics or spans; [`SpannedParser`] does.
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

    /// Feed a chunk of bytes. May call `handler.handle()` zero or more times.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.buf.extend_from_slice(chunk);
        self.advance(false);
    }

    /// Deliver the events of the remaining input.
    pub fn finish(mut self) {
        self.advance(true);
    }

    fn advance(&mut self, eof: bool) {
        let handler = &mut self.handler;
        self.chunks
            .advance(eof, |event, _| handler.handle(event.into_owned()), drop);
    }
}

/// What a [`SpannedParser`] delivers. Spans are byte ranges in the whole input.
#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    /// An event with its span, as from
    /// [`EventIter::next_with_span`](crate::EventIter::next_with_span).
    Event(OwnedEvent, Span),
    /// Follows the events of the construct it is about.
    Diagnostic(Diagnostic),
}

/// Like [`StreamingParser`], with spans and diagnostics.
pub struct SpannedParser<H: Handler<Parsed>> {
    handler: H,
    chunks: Chunks,
}

impl<H: Handler<Parsed>> SpannedParser<H> {
    pub fn new(handler: H) -> Self {
        SpannedParser {
            handler,
            chunks: Chunks::new(),
        }
    }

    /// Feed a chunk of bytes. May call `handler.handle()` zero or more times.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.buf.extend_from_slice(chunk);
        self.advance(false);
    }

    /// Deliver what the remaining input holds.
    pub fn finish(mut self) {
        self.advance(true);
    }

    fn advance(&mut self, eof: bool) {
        let handler = std::cell::RefCell::new(&mut self.handler);
        self.chunks.advance(
            eof,
            |event, span| {
                handler
                    .borrow_mut()
                    .handle(Parsed::Event(event.into_owned(), span));
            },
            |diagnostic| handler.borrow_mut().handle(Parsed::Diagnostic(diagnostic)),
        );
    }
}

/// The input not yet parsed, and the state at its start.
struct Chunks {
    buf: Vec<u8>,
    /// Offset of `buf` in the input.
    base: usize,
    state: State,
    open: Vec<OpenEvent>,
    /// Parsing resumes once this much input is held. It doubles with each failed attempt at the
    /// same construct, which keeps the total time linear.
    needed: usize,
}

impl Chunks {
    fn new() -> Self {
        Chunks {
            buf: Vec::new(),
            base: 0,
            state: State::new(),
            open: Vec::new(),
            needed: 1,
        }
    }

    fn advance(
        &mut self,
        eof: bool,
        mut event: impl FnMut(Event<'_>, Span),
        mut diagnostic: impl FnMut(Diagnostic),
    ) {
        if !eof && self.buf.len() < self.needed {
            return;
        }
        let mut machine = Machine::new(&self.buf, self.base, eof, self.state.clone());
        let mut queue = Queue {
            open: self.open.clone(),
            ..Queue::default()
        };
        loop {
            // A step that runs out of input is undone: what it queued is dropped, and
            // `self.state` and `self.open` still describe the position before it.
            if !matches!(machine.step(&mut queue), Ok(true)) {
                break;
            }
            for (parsed, span) in queue.events.drain(..) {
                event(parsed, span);
            }
            queue.diagnostics.drain(..).for_each(&mut diagnostic);
            self.state.clone_from(&machine.state);
            self.open.clone_from(&queue.open);
        }
        let consumed = machine.pos;
        self.buf.drain(..consumed);
        self.base += consumed;
        self.needed = (self.buf.len() * 2).max(1);
    }
}

/// [`StreamingParser`] for a plain callback.
pub struct BatchSink<F: FnMut(OwnedEvent)> {
    parser: StreamingParser<F>,
}

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            parser: StreamingParser::new(callback),
        }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.parser.feed(chunk);
    }

    /// Deliver the events of the remaining input.
    pub fn finish(self) {
        self.parser.finish();
    }
}
