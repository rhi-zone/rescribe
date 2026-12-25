//! Chunk-driven Org-mode parsing.
//!
//! Chunks may be split anywhere, including inside a UTF-8 sequence; the result
//! is the same as parsing the concatenated input. The parser keeps the text of
//! the construct it is in the middle of: a line, a paragraph, or, because Org
//! only recognizes a `#+begin_x` block, drawer or LaTeX environment that is
//! closed, everything from its opening line until the closing line (or the next
//! heading) arrives.
//!
//! ```
//! use org_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"* Hel");
//! p.feed(b"lo\n\nA paragraph.\n");
//! p.finish();
//! assert_eq!(events.len(), 6);
//! ```

use crate::ast::{Diagnostic, OrgDoc, Span};
use crate::block::{Machine, Window};
use crate::decode::{Decoder, Log};
use crate::events::{Event, OwnedEvent};
use crate::parse::TreeBuilder;
use crate::sink::{AsEvents, Receive, Sink};

pub use rescribe_format_api::Handler;

/// A sink that keeps diagnostics.
trait Logs {
    fn log(&mut self) -> &mut Log;
}

/// The block machine plus the text it may still ask for.
struct Feeder {
    decoder: Decoder,
    machine: Machine,
    text: String,
    /// Document offset of `text`.
    base: usize,
}

impl Feeder {
    fn new() -> Self {
        Feeder {
            decoder: Decoder::default(),
            machine: Machine::new(),
            text: String::new(),
            base: 0,
        }
    }

    fn feed<S: Logs + for<'s> Sink<'s>>(&mut self, chunk: &[u8], sink: &mut S) {
        let before = self.text.len();
        self.decoder.decode(chunk, &mut self.text, sink.log());
        // The machine works in whole lines.
        if self.text.as_bytes()[before..].contains(&b'\n') {
            self.run(false, sink);
        }
    }

    fn finish<S: Logs + for<'s> Sink<'s>>(&mut self, sink: &mut S) {
        self.decoder.finish(&mut self.text, sink.log());
        self.run(true, sink);
    }

    fn run<S: for<'s> Sink<'s>>(&mut self, complete: bool, sink: &mut S) {
        let window = Window {
            text: &self.text,
            base: self.base,
            complete,
        };
        while self.machine.advance(&window, sink) {}
        // Moving the kept text costs its length, so wait until as much can go.
        let done = self.machine.keep_from() - self.base;
        if done > self.text.len() / 2 {
            self.text.drain(..done);
            self.base += done;
        }
    }
}

/// Chunk-driven parser that builds the tree as input arrives.
pub struct BatchParser {
    feeder: Feeder,
    builder: TreeBuilder,
}

impl Default for BatchParser {
    fn default() -> Self {
        Self::new()
    }
}

impl Logs for TreeBuilder {
    fn log(&mut self) -> &mut Log {
        &mut self.log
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

    pub fn finish(mut self) -> (OrgDoc, Vec<Diagnostic>) {
        self.feeder.finish(&mut self.builder);
        self.builder.finish()
    }
}

struct ToHandler<H> {
    handler: H,
    log: Log,
}

impl<'s, H: Handler<OwnedEvent>> Receive<'s> for ToHandler<H> {
    fn event(&mut self, event: Event<'s>, _span: Span) {
        self.handler.handle(event.into_owned());
    }
    fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.log.diagnostic(diagnostic);
    }
}

impl<H> Logs for AsEvents<ToHandler<H>> {
    fn log(&mut self) -> &mut Log {
        &mut self.0.log
    }
}

/// Chunk-driven parser that hands each event to a [`Handler`].
///
/// Diagnostics do not go to the handler: collect them with
/// [`take_diagnostics`](Self::take_diagnostics) along the way, or all at the end
/// with [`finish_with_diagnostics`](Self::finish_with_diagnostics).
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    sink: AsEvents<ToHandler<H>>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::new(),
            sink: AsEvents(ToHandler {
                handler,
                log: Log::default(),
            }),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    /// The diagnostics since the last call.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.sink.0.log.diagnostics)
    }

    pub fn finish(self) {
        self.finish_with_diagnostics();
    }

    /// Finish, and return the diagnostics not taken yet.
    pub fn finish_with_diagnostics(mut self) -> Vec<Diagnostic> {
        self.feeder.finish(&mut self.sink);
        self.take_diagnostics()
    }
}

#[cfg(all(test, feature = "read"))]
mod tests {
    use super::*;

    const INPUT: &str = "#+TITLE: é\n* H\n:PROPERTIES:\n:A: b\n:END:\n\n1. a\n\n   #+begin_src c\n   x\n\n   y\n   #+end_src\n2. b\n\n#+begin_quote\nq\n\n#+begin_src never closed\n#+end_quote\n\n:open:\ntext\n";

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let whole: Vec<OwnedEvent> = crate::events(INPUT).map(Event::into_owned).collect();
        for size in [1, 2, 3, 7, 64] {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|e| events.push(e));
            for chunk in INPUT.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, whole, "chunk size {size}");
        }
    }

    #[test]
    fn events_arrive_before_finish_and_text_is_released() {
        let mut count = 0;
        let mut parser = StreamingParser::new(|_| count += 1);
        for _ in 0..1000 {
            parser.feed(b"a paragraph\n\n");
        }
        assert!(parser.feeder.text.len() < 100);
        drop(parser);
        assert_eq!(count, 3000);
    }

    #[test]
    fn every_api_reports_the_same_diagnostics() {
        use rescribe_format_api::{Events as _, Parse as _};
        let input = b"a\xffb\n\n#+begin_quote\ntext\n\n#+BEGIN: name\n";
        let expected = OrgDoc::parse(input).1;
        assert_eq!(expected.len(), 3);
        let mut events = OrgDoc::events(input);
        while events.next().is_some() {}
        assert_eq!(events.diagnostics(), expected);
        let mut parser = StreamingParser::new(|_| {});
        for byte in input {
            parser.feed(&[*byte]);
        }
        assert_eq!(parser.finish_with_diagnostics(), expected);
    }

    #[test]
    fn invalid_utf8_keeps_spans_on_the_input() {
        let input = b"a\xffb\n\nword\n";
        let (doc, diagnostics) = crate::parse::parse_bytes(input);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(doc.blocks[1].span(), Span::new(5, 9));
        let mut parser = BatchParser::new();
        for byte in input {
            parser.feed(&[*byte]);
        }
        assert_eq!(parser.finish().0.blocks[1].span(), Span::new(5, 9));
    }
}
