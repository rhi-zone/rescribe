//! Parsing input that arrives in chunks.
//!
//! ```no_run
//! use rst_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"Section\n=====");
//! p.feed(b"==\n\nA paragraph.\n");
//! p.finish();
//! ```

use crate::ast::RstDoc;
use crate::block::{Cx, Machine, bom_len};
use crate::events::OwnedEvent;
use crate::parse::Decoder;
use crate::sink::{EventSink, Owned};
use rescribe_format_api::Diagnostic;

pub use rescribe_format_api::Handler;

/// Collects chunks and returns the tree on [`BatchParser::finish`]. Holds the
/// whole input; use [`StreamingParser`] to avoid that.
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

    pub fn finish(self) -> RstDoc<'static> {
        crate::parse::parse_bytes(&self.buf).0
    }
}

/// Parses chunks as they arrive and reports events to a [`Handler`].
///
/// Holds the source text of the one unfinished leaf construct (a paragraph, a
/// literal block, a table, ...) and a small record per open container. A block
/// quote, or the body of a definition, field, footnote or directive, is held up
/// to the first line indented one column, or to its end: its structure depends on
/// its least indented line. Diagnostics are kept until taken.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    machine: Machine,
    /// Bytes of the line that has not ended yet.
    partial: Vec<u8>,
    /// Complete lines from absolute offset `base` on.
    text: String,
    base: usize,
    started: bool,
    decoder: Decoder,
    diagnostics: Vec<Diagnostic>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            machine: Machine::new(),
            partial: Vec::new(),
            text: String::new(),
            base: 0,
            started: false,
            decoder: Decoder::default(),
            diagnostics: Vec::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let Some(end) = chunk.iter().rposition(|&b| b == b'\n') else {
            self.partial.extend_from_slice(chunk);
            return;
        };
        self.partial.extend_from_slice(&chunk[..=end]);
        self.advance(false);
        self.partial.extend_from_slice(&chunk[end + 1..]);
    }

    /// Feed the lines from `pos` on, and at the end of the input finish.
    fn drive(&mut self, mut pos: usize, finish: bool) {
        let known = self.diagnostics.len();
        let (handler, decoder) = (&mut self.handler, &self.decoder);
        let mut sink = EventSink {
            emit: |mut event: OwnedEvent| {
                event.span = decoder.span(event.span);
                handler.handle(event);
            },
            diagnostics: &mut self.diagnostics,
        };
        let mut cx = Cx {
            src: &self.text,
            base: self.base,
            sink: &mut Owned(&mut sink),
        };
        while pos < self.base + self.text.len() {
            pos = self.machine.feed_line(&mut cx, pos);
        }
        if finish {
            self.machine.finish(&mut cx);
        }
        for d in &mut self.diagnostics[known..] {
            d.span = self.decoder.span(d.span);
        }
    }

    fn advance(&mut self, finish: bool) {
        let mut pos = self.base + self.text.len();
        let partial = std::mem::take(&mut self.partial);
        let decoded = self.decoder.decode(&partial, &mut self.diagnostics);
        self.text.push_str(&decoded);
        if !self.started && !self.text.is_empty() {
            self.started = true;
            pos += bom_len(&self.text);
        }
        self.drive(pos, finish);
        let end = self.base + self.text.len();
        let keep = self.machine.retained_from(end);
        // Moving the tail only once it is the smaller part keeps this linear.
        if (keep - self.base) * 2 >= self.text.len() {
            self.text.drain(..keep - self.base);
            self.base = keep;
            self.decoder
                .forget_before(self.machine.earliest_start(keep));
        }
    }

    /// Take the problems found so far.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    /// Finish the document; returns the diagnostics not taken before.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        self.advance(true);
        self.diagnostics
    }
}
