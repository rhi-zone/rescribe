//! Parsers for input that arrives in chunks.
//!
//! ```
//! use markua::OwnedMarkuaEvent;
//! use markua::batch::StreamingParser;
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedMarkuaEvent| events.push(event));
//! parser.feed(b"# Hel");
//! parser.feed(b"lo\n\nA paragraph.\n");
//! parser.finish();
//! assert_eq!(events[1], OwnedMarkuaEvent::Text("Hello".into()));
//! ```

use crate::ast::{Diagnostic, MarkuaDoc, Span};
use crate::block::{BlockParser, line_len};
use crate::content::Line;
use crate::events::{EventSink, Events, MarkuaEvent, OwnedMarkuaEvent};
use crate::parse::TreeBuilder;
use crate::sink::Sink;

pub use rescribe_format_api::Handler;

/// Cuts chunks into lines. Holds only an unfinished line.
#[derive(Default)]
struct Lines {
    parser: BlockParser,
    partial: Vec<u8>,
    /// Source offset of the start of the current line.
    start: usize,
    /// The last line ended with CR, so an LF that comes next belongs to it.
    after_cr: bool,
}

impl Lines {
    fn feed(&mut self, mut chunk: &[u8], sink: &mut impl Sink) {
        while !chunk.is_empty() {
            if std::mem::take(&mut self.after_cr) && chunk[0] == b'\n' {
                self.start += 1;
                chunk = &chunk[1..];
                continue;
            }
            let Some(len) = line_len(chunk) else {
                self.partial.extend_from_slice(chunk);
                return;
            };
            let bytes = if self.partial.is_empty() {
                &chunk[..len]
            } else {
                self.partial.extend_from_slice(&chunk[..len]);
                &self.partial[..]
            };
            self.parser.line(&Line::new(bytes, self.start), sink);
            self.start += bytes.len() + 1;
            self.partial.clear();
            self.after_cr = chunk[len] == b'\r';
            chunk = &chunk[len + 1..];
        }
    }

    /// Returns the length of the input.
    fn finish(mut self, sink: &mut impl Sink) -> usize {
        if !self.partial.is_empty() {
            self.parser
                .line(&Line::new(&self.partial, self.start), sink);
        }
        self.parser.finish(sink);
        self.start + self.partial.len()
    }
}

/// Builds the tree from chunks, without holding the input.
#[derive(Default)]
pub struct BatchParser {
    lines: Lines,
    tree: TreeBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.lines.feed(chunk, &mut self.tree);
    }

    pub fn finish(mut self) -> (MarkuaDoc, Vec<Diagnostic>) {
        let len = self.lines.finish(&mut self.tree);
        self.tree.finish(len)
    }
}

/// Hands events to a [`Handler`] as soon as the block they belong to is
/// complete; containers start as soon as their marker is read.
///
/// Between calls it holds the unfinished line, the text of the unfinished
/// leaf block, and the stack of open containers. Tables are handed on row by
/// row.
pub struct StreamingParser<H: Handler<OwnedMarkuaEvent>> {
    lines: Lines,
    sink: Events<HandlerSink<H>>,
}

/// A [`StreamingParser`] for a closure.
pub type BatchSink<F> = StreamingParser<F>;

struct HandlerSink<H>(H);

impl<H: Handler<OwnedMarkuaEvent>> EventSink for HandlerSink<H> {
    fn event(&mut self, event: MarkuaEvent<'_>, _span: Span) {
        self.0.handle(event.into_owned());
    }
}

impl<H: Handler<OwnedMarkuaEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            lines: Lines::default(),
            sink: Events(HandlerSink(handler)),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.lines.feed(chunk, &mut self.sink);
    }

    pub fn finish(mut self) {
        self.lines.finish(&mut self.sink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = "# Title\r\n\r\n- a\n  - b\r\n\n\n  {i: \"x\"}\n  ```rust\n\n  let é = 1;\n  \
        ```\n| h |\n|---|\n| c |\n\nterm\n: def\n: more\n\n  para\n\n[^n]: note\rlast *line*";

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let expected: Vec<_> = crate::events_str(INPUT).collect();
        for size in 1..INPUT.len() {
            let mut events: Vec<OwnedMarkuaEvent> = Vec::new();
            let mut parser = StreamingParser::new(|event| events.push(event));
            for chunk in INPUT.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, expected, "chunks of {size}");
        }
    }

    #[test]
    fn batch_parser_matches_parse() {
        let mut parser = BatchParser::new();
        for byte in INPUT.as_bytes() {
            parser.feed(std::slice::from_ref(byte));
        }
        assert_eq!(parser.finish(), crate::parse_str(INPUT));
    }

    #[test]
    fn events_arrive_before_finish() {
        let mut count = 0;
        let mut parser = StreamingParser::new(|_: OwnedMarkuaEvent| count += 1);
        parser.feed(b"one\n\ntwo\n");
        // The second paragraph is still open.
        drop(parser);
        assert_eq!(count, 3);
    }
}
