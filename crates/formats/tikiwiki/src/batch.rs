//! Parsers for input that arrives in chunks.
//!
//! Memory use is that of the largest block: a paragraph, table or code block
//! is held until it is complete. An opening `~np~`, `~pp~`, `||` or plugin
//! tag that is never closed is only known to be text at the end of the input,
//! so it holds the input from there on. `{QUOTE()}`, `{DIV()}`, `{CENTER()}`
//! and `{BOX()}` at the start of a block don't: what is in them is delivered
//! as it is read, whether they are closed or not.
//!
//! ```no_run
//! use tikiwiki::batch::StreamingParser;
//! use tikiwiki::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"! Hello\n\n");
//! p.feed(b"A paragraph.\n");
//! p.finish();
//! ```

pub use rescribe_format_api::Handler;

use crate::ast::{Diagnostic, TikiwikiDoc};
use crate::block::Driver;
use crate::decode::Repairs;
use crate::events::{Event, OwnedEvent};
use crate::scan::Window;
use crate::sink::{EventSink, Receive, Sink};
use crate::tree::TreeBuilder;

/// The unread part of the input, and the parser reading it.
struct Chunks {
    text: String,
    /// Offset of `text` in the decoded input.
    base: usize,
    /// The beginning of a UTF-8 sequence that the last chunk ended in.
    partial: Vec<u8>,
    /// Where decoding changed the length of the input, if spans are needed.
    repairs: Option<Repairs>,
    driver: Driver,
}

impl Chunks {
    fn new(repairs: Option<Repairs>) -> Self {
        Chunks {
            text: String::new(),
            base: 0,
            partial: Vec::new(),
            repairs,
            driver: Driver::new(),
        }
    }

    fn decode(&mut self, chunk: &[u8]) {
        let joined;
        let mut bytes = if self.partial.is_empty() {
            chunk
        } else {
            self.partial.extend_from_slice(chunk);
            joined = std::mem::take(&mut self.partial);
            &joined
        };
        loop {
            match std::str::from_utf8(bytes) {
                Ok(valid) => return self.text.push_str(valid),
                Err(e) => {
                    let (valid, rest) = bytes.split_at(e.valid_up_to());
                    self.text.push_str(&String::from_utf8_lossy(valid));
                    let Some(len) = e.error_len() else {
                        self.partial = rest.to_vec();
                        return;
                    };
                    self.replace(len);
                    bytes = &rest[len..];
                }
            }
        }
    }

    /// Stand in for `len` invalid bytes.
    fn replace(&mut self, len: usize) {
        if let Some(repairs) = &mut self.repairs {
            repairs.add(self.base + self.text.len(), len);
        }
        self.text.push(char::REPLACEMENT_CHARACTER);
    }

    fn feed(&mut self, chunk: &[u8], sink: &mut impl for<'a> Sink<'a>) {
        self.decode(chunk);
        self.run(false, sink);
        let used = self.driver.needed_from() - self.base;
        // Moving the rest costs no more than what is dropped.
        if used > 0 && used >= self.text.len() - used {
            self.text.drain(..used);
            self.base += used;
        }
    }

    fn finish(&mut self, sink: &mut impl for<'a> Sink<'a>) {
        if !self.partial.is_empty() {
            self.replace(self.partial.len());
        }
        self.run(true, sink);
    }

    fn run(&mut self, complete: bool, sink: &mut impl for<'a> Sink<'a>) {
        let window = Window {
            text: &self.text,
            base: self.base,
        };
        while self.driver.step(window, complete, sink) {}
    }
}

/// Chunk-driven parser that builds the AST as the input arrives.
pub struct BatchParser {
    chunks: Chunks,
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
            chunks: Chunks::new(Some(Repairs::default())),
            builder: TreeBuilder::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.feed(chunk, &mut self.builder);
    }

    /// Invalid UTF-8 is replaced by U+FFFD, with a diagnostic; spans are
    /// offsets into the input as fed all the same.
    pub fn finish(mut self) -> (TikiwikiDoc, Vec<Diagnostic>) {
        self.chunks.finish(&mut self.builder);
        let Chunks {
            text,
            base,
            repairs,
            ..
        } = self.chunks;
        let mut parsed = self.builder.finish(base + text.len());
        if let Some(repairs) = repairs {
            repairs.apply(&mut parsed);
        }
        parsed
    }
}

/// Chunk-driven parser that passes events to a [`Handler`] as soon as the
/// block they belong to is complete.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    chunks: Chunks,
    sink: EventSink<Handling<H>>,
}

struct Handling<H>(H);

impl<'a, H: Handler<OwnedEvent>> Receive<'a> for Handling<H> {
    fn receive(&mut self, event: Event<'a>) {
        self.0.handle(event.into_owned());
    }
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            chunks: Chunks::new(None),
            sink: EventSink(Handling(handler)),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.feed(chunk, &mut self.sink);
    }

    /// Deliver the events that depended on whether more input follows.
    pub fn finish(mut self) {
        self.chunks.finish(&mut self.sink);
    }
}

/// [`StreamingParser`] with a closure as its handler.
pub struct BatchSink<F: FnMut(OwnedEvent)> {
    parser: StreamingParser<F>,
}

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink {
            parser: StreamingParser::new(callback),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.parser.feed(chunk);
    }

    pub fn finish(self) {
        self.parser.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_format_api::Span;

    #[test]
    #[cfg(feature = "reader-ast")]
    fn batch_parser_equals_parse() {
        let input = "! Title\n\n* a\n** b\n\n||x|y\nz||\ntail ~np~ é\n\n__~/np~\n";
        let mut p = BatchParser::new();
        for b in input.as_bytes().chunks(1) {
            p.feed(b);
        }
        assert_eq!(p.finish(), crate::parse(input));
    }

    #[test]
    fn events_arrive_before_the_end() {
        let count = std::cell::Cell::new(0);
        let mut p = StreamingParser::new(|_| count.set(count.get() + 1));
        p.feed(b"! Hello\n\nmore");
        assert_eq!(count.get(), 3);
        p.finish();
        assert_eq!(count.get(), 6);
    }

    #[test]
    fn invalid_utf8_keeps_original_offsets() {
        let mut p = BatchParser::new();
        p.feed(b"a\xff\n\n! b");
        let (doc, _) = p.finish();
        let crate::Block::Heading { span, .. } = &doc.blocks[1] else {
            panic!("expected a heading");
        };
        assert_eq!(*span, Span::new(4, 7));
    }
}
