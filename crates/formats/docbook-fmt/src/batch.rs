//! Chunk-driven readers.
//!
//! Both hold only the construct that the input so far leaves unfinished: a
//! tag, comment, text run and so on. Text is one event up to the next markup
//! or entity reference, so a run is held until its end arrives.
//!
//! ```
//! use docbook_fmt::batch::StreamingParser;
//! use docbook_fmt::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"<article><para>Hel");
//! p.feed(b"lo</para></article>");
//! p.finish();
//! assert_eq!(events.len(), 5);
//! ```

use crate::ast::{Diagnostic, DocBookDoc};
use crate::events::{EventSink, OwnedEvent};
use crate::parse::TreeBuilder;
use crate::scan::Scanner;
use crate::utf16::Utf16;

pub use rescribe_format_api::Handler;

/// The unfinished end of the input, and the tokenizer reading it.
struct Window {
    buf: Vec<u8>,
    /// Missing until enough input has arrived to tell whether it is UTF-16.
    scanner: Option<Scanner>,
}

impl Window {
    fn new() -> Self {
        Window {
            buf: Vec::new(),
            scanner: None,
        }
    }

    /// Take a chunk. `step` runs the tokenizer on the window until it wants
    /// more input.
    fn feed(&mut self, chunk: &[u8], step: impl FnOnce(&mut Scanner, &[u8])) {
        if let Some(scanner) = &mut self.scanner {
            scanner.receive(chunk, &mut self.buf);
        } else {
            self.buf.extend_from_slice(chunk);
            if self.buf.len() < 2 {
                return;
            }
            self.detect();
        }
        if let Some(scanner) = &mut self.scanner {
            step(scanner, &self.buf);
            self.buf.drain(..scanner.compact());
        }
    }

    fn finish(mut self, step: impl FnOnce(&mut Scanner, &[u8])) -> Vec<Diagnostic> {
        let mut scanner = self.scanner.take().unwrap_or_else(Scanner::new);
        scanner.receive_end(&mut self.buf);
        step(&mut scanner, &self.buf);
        scanner.into_diagnostics()
    }

    fn detect(&mut self) {
        self.scanner = Some(match Utf16::detect(&self.buf) {
            Some((converter, mark)) => {
                let mut scanner = Scanner::for_utf16(converter);
                let input = std::mem::take(&mut self.buf);
                scanner.receive(&input[mark..], &mut self.buf);
                scanner
            }
            None => Scanner::new(),
        });
    }
}

/// Chunk-driven parser that returns the AST on finish.
pub struct BatchParser {
    window: Window,
    tree: TreeBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser {
            window: Window::new(),
            tree: TreeBuilder::default(),
        }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        let tree = &mut self.tree;
        self.window.feed(
            chunk,
            |scanner, window| {
                while scanner.next(window, false, tree) {}
            },
        );
    }

    /// Finish parsing and return the AST.
    pub fn finish(mut self) -> (DocBookDoc, Vec<Diagnostic>) {
        let tree = &mut self.tree;
        let diagnostics = self
            .window
            .finish(|scanner, window| while scanner.next(window, true, tree) {});
        (self.tree.finish(), diagnostics)
    }
}

impl Default for BatchParser {
    fn default() -> Self {
        BatchParser::new()
    }
}

/// Chunk-driven parser that gives a [`Handler`] each event as soon as the
/// input so far determines it. The events don't depend on how the input is
/// split into chunks.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    window: Window,
    handler: H,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            window: Window::new(),
            handler,
        }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        let handler = &mut self.handler;
        self.window.feed(chunk, |scanner, window| {
            deliver(scanner, window, false, handler);
        });
    }

    /// Signal the end of the input and deliver the remaining events.
    pub fn finish(self) -> Vec<Diagnostic> {
        let mut handler = self.handler;
        self.window.finish(|scanner, window| {
            deliver(scanner, window, true, &mut handler);
        })
    }
}

fn deliver(
    scanner: &mut Scanner,
    window: &[u8],
    last: bool,
    handler: &mut impl Handler<OwnedEvent>,
) {
    let mut sink = EventSink::default();
    while scanner.next(window, last, &mut sink) {
        if let Some((event, _)) = sink.0.take() {
            handler.handle(event.into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Event, EventIter};

    const INPUTS: [&str; 7] = [
        "\u{feff}<?xml version=\"1.0\"?>\r\n<!DOCTYPE a [ <!-- it's ] > --> <?p ]?> <!ENTITY e \"]>\"> ]>\r\n<a b='>' c = \"&e;\">x\r\ny&#x41;&e;z</a >",
        "<a><!-- - -- > --><![CDATA[ ]] ]]]><?p ? > ??></a>",
        "<a>\u{e9}\u{4e2d}&amp;&nope;&bad <b>x</a></b></",
        "<a><!-- never <b c='x' closed",
        "<a><![CDATA[ x <!DOCTYPE y [ <? z",
        "<!DOCTYPE a <a><b c=d e/></a>",
        "&#12;&#1",
    ];

    /// The inputs in UTF-8, and in UTF-16 with and without a mark.
    fn encoded_inputs() -> Vec<Vec<u8>> {
        let mut inputs = Vec::new();
        for input in INPUTS {
            inputs.push(input.as_bytes().to_vec());
            let units: Vec<u16> = input.encode_utf16().collect();
            inputs.push(units.iter().flat_map(|u| u.to_le_bytes()).collect());
            // Ends with half a character.
            let mark = [0xFE, 0xFF].into_iter();
            let bytes = units.iter().flat_map(|u| u.to_be_bytes());
            inputs.push(mark.chain(bytes).chain([0xD8]).collect());
        }
        inputs
    }

    #[test]
    fn chunk_boundaries_do_not_matter() {
        for input in encoded_inputs() {
            let mut iter = EventIter::new(&input);
            let expected: Vec<_> = iter.by_ref().map(Event::into_owned).collect();
            for size in [1, 2, 3, 7, 1000] {
                let mut events = Vec::new();
                let mut parser = StreamingParser::new(|e: OwnedEvent| events.push(e));
                for chunk in input.chunks(size) {
                    parser.feed(chunk);
                }
                let diagnostics = parser.finish();
                assert_eq!(events, expected, "{input:?} in chunks of {size}");
                assert_eq!(diagnostics, iter.diagnostics(), "{input:?} by {size}");
            }
        }
    }

    #[test]
    fn batch_equals_parse() {
        for input in encoded_inputs() {
            let mut parser = BatchParser::new();
            for chunk in input.chunks(3) {
                parser.feed(chunk);
            }
            assert_eq!(parser.finish(), crate::parse::parse(&input));
        }
    }

    #[test]
    fn holds_only_the_unfinished_construct() {
        let mut parser = StreamingParser::new(|_: OwnedEvent| {});
        for _ in 0..1000 {
            parser.feed(b"<para>some text</para>\n<par");
            assert_eq!(parser.window.buf, b"\n<par");
            parser.feed(b"a/>");
        }
    }
}
