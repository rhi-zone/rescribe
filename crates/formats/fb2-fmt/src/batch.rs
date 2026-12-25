//! The chunk-driven reader.

use std::borrow::Cow;

use rescribe_format_api::{Diagnostic, Handler, Span};

use crate::ast::{Attribute, Tag};
use crate::encoding::Utf16;
use crate::events::{Event, OwnedEvent};
use crate::machine::{Leaf, Machine, Sink};

/// Parses input that arrives in chunks, split anywhere, and hands each event to a handler as soon
/// as its token is complete.
///
/// It keeps the unfinished token, the names of the open elements, the entities that the doctype
/// declares, and the diagnostics until they are taken. The largest token is usually the data of a
/// `<binary>`, which is a single text event.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    machine: Machine,
    /// The first bytes, until there are enough to recognize UTF-16.
    start: Option<Vec<u8>>,
    buffer: Vec<u8>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            machine: Machine::default(),
            start: Some(Vec::new()),
            buffer: Vec::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.take(chunk, false);
        self.run(false);
        let consumed = self.machine.consumed();
        if consumed > 0 {
            self.buffer.drain(..consumed);
            self.machine.discard(consumed);
        }
    }

    /// Handle what the last chunks left unfinished, close the elements still open, and return what
    /// was wrong with the input.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        self.take(&[], true);
        self.run(true);
        self.machine.diagnostics
    }

    /// What was wrong with the input so far. [`StreamingParser::finish`] returns only the rest, so
    /// that very malformed input doesn't need memory for all of its diagnostics.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.machine.diagnostics)
    }

    fn take(&mut self, chunk: &[u8], last: bool) {
        let Some(start) = &mut self.start else {
            self.machine.receive(chunk, last, &mut self.buffer);
            return;
        };
        start.extend_from_slice(chunk);
        if start.len() < 2 && !last {
            return;
        }
        let start = std::mem::take(start);
        self.start = None;
        let mut input = &start[..];
        if let Some((utf16, rest)) = Utf16::detect(input) {
            self.machine.set_utf16(utf16);
            input = rest;
        }
        self.machine.receive(input, last, &mut self.buffer);
    }

    fn run(&mut self, eof: bool) {
        let mut sink = Forward(&mut self.handler);
        while self.machine.step(&self.buffer, eof, &mut sink) {}
    }
}

struct Forward<'h, H>(&'h mut H);

impl<'a, H: Handler<OwnedEvent>> Sink<'a> for Forward<'_, H> {
    fn start(&mut self, tag: &Tag, attributes: Vec<Attribute<'a>>, _start: usize) {
        self.0.handle(Event::StartElement {
            tag: tag.clone(),
            attributes: attributes.into_iter().map(Attribute::into_owned).collect(),
        });
    }

    fn end(&mut self, tag: Tag, _end: usize) {
        self.0.handle(Event::EndElement { tag });
    }

    fn leaf(&mut self, kind: Leaf, text: Cow<'a, str>, _span: Span) {
        self.0.handle(Event::leaf(kind, text).into_owned());
    }
}
