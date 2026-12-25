//! Reading input that arrives in chunks.
//!
//! None of these keep the input. They hold the bytes of an unfinished token and
//! the state of the parser, which is at most a paragraph or a table row.

use crate::ast::{Diagnostic, RtfDoc};
use crate::events::{TokenEvent, token_event};
use crate::lex::next_token;
use crate::machine::Feeder;
use crate::parse::DocBuilder;
use crate::sem_events::{EventQueue, OwnedEvent};

pub use rescribe_format_api::Handler;

/// Builds an [`RtfDoc`] from chunks.
pub struct BatchParser {
    feeder: Feeder<DocBuilder>,
}

impl Default for BatchParser {
    fn default() -> Self {
        Self::new()
    }
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser {
            feeder: Feeder::new(DocBuilder::default()),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, |_| {});
    }

    pub fn finish(self) -> (RtfDoc, Vec<Diagnostic>) {
        let (builder, diagnostics, len) = self.feeder.finish(|_| {});
        (builder.finish(len), diagnostics)
    }
}

/// Calls a function for each token.
pub struct BatchSink<F: FnMut(TokenEvent)> {
    callback: F,
    buf: Vec<u8>,
    base: usize,
}

impl<F: FnMut(TokenEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            callback,
            buf: Vec::new(),
            base: 0,
        }
    }

    /// A run of text is reported in pieces if chunks divide it.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
        self.run(false);
    }

    pub fn finish(mut self) {
        self.run(true);
    }

    fn run(&mut self, eof: bool) {
        let mut pos = 0;
        while let Some((token, end)) = next_token(&self.buf, pos, eof) {
            let source = &self.buf[pos..end];
            (self.callback)(token_event(token, source, self.base + pos));
            pos = end;
        }
        self.buf.drain(..pos);
        self.base += pos;
    }
}

/// Calls a [`Handler`] with the same events, in the same order, as
/// `RtfDoc::events` gives for the whole input, however it is divided.
///
/// ```
/// use rtf_fmt::{Event, OwnedEvent, batch::StreamingParser};
///
/// let mut text = String::new();
/// let mut parser = StreamingParser::new(|event: OwnedEvent| {
///     if let Event::Text(t) = event {
///         text.push_str(&t);
///     }
/// });
/// parser.feed(br"{\rtf1 Hel");
/// parser.feed(br"lo\par}");
/// parser.finish();
/// assert_eq!(text, "Hello");
/// ```
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder<EventQueue>,
    handler: H,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::new(EventQueue::default()),
            handler,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let handler = &mut self.handler;
        self.feeder.feed(chunk, |queue| deliver(queue, handler));
    }

    pub fn finish(mut self) {
        self.feeder
            .finish(|queue| deliver(queue, &mut self.handler));
    }

    /// Problems found in the input so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.feeder.diagnostics()
    }
}

fn deliver<H: Handler<OwnedEvent>>(queue: &mut EventQueue, handler: &mut H) {
    while let Some(event) = queue.pop() {
        handler.handle(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::SAMPLES;
    use rescribe_format_api::Parse;

    fn stream(input: &[u8], chunk: usize) -> Vec<OwnedEvent> {
        let mut events = Vec::new();
        let mut parser = StreamingParser::new(|e| events.push(e));
        input.chunks(chunk).for_each(|c| parser.feed(c));
        parser.finish();
        events
    }

    #[test]
    fn chunks_do_not_matter() {
        for input in SAMPLES {
            let expected: Vec<_> = crate::events_str(input).collect();
            for size in [1, 2, 3, 7, 4096] {
                let events = stream(input.as_bytes(), size);
                assert_eq!(events, expected, "{input} by {size}");
            }
            let mut parser = BatchParser::new();
            input.as_bytes().chunks(1).for_each(|c| parser.feed(c));
            assert_eq!(parser.finish(), RtfDoc::parse(input.as_bytes()), "{input}");
        }
    }

    #[test]
    fn events_arrive_before_the_end() {
        let mut events = Vec::new();
        let mut parser = StreamingParser::new(|e| events.push(e));
        parser.feed(br"{\rtf1 one\par two");
        drop(parser);
        assert_eq!(events.len(), 4);
    }

    #[test]
    fn memory_does_not_grow_with_the_input() {
        use crate::alloc_probe::{CURRENT_BYTES, PEAK_BYTES};
        let peak = |paragraphs: usize| {
            let mut parser = StreamingParser::new(|_: OwnedEvent| {});
            parser.feed(br"{\rtf1");
            let before = CURRENT_BYTES.with(|c| c.get());
            PEAK_BYTES.with(|p| p.set(before));
            for _ in 0..paragraphs {
                parser.feed(br"\pard\qc some {\b bold} text\par\trowd\cellx9 c\cell\row");
            }
            parser.finish();
            PEAK_BYTES.with(|p| p.get()) - before
        };
        let small = peak(10);
        assert!(peak(5_000) <= small * 2);
    }
}
