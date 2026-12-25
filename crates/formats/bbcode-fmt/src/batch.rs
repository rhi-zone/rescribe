//! Chunk-driven BBCode parsers.
//!
//! All of them parse while input arrives and hold only the unfinished
//! construct: a text line, a tag, a line with an unclosed `[img]`, or a verbatim block such as `[code]` until
//! its end tag. An unclosed `[code]` therefore holds the rest of the input,
//! since its content is reported as one event.
//!
//! ```
//! use bbcode_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"[b]Hel");
//! parser.feed(b"lo[/b]\n\nA paragraph.\n");
//! parser.finish();
//! assert_eq!(events[2], OwnedEvent::Text("Hello".into()));
//! ```

use crate::ast::{BbcodeDoc, Diagnostic};
use crate::events::{Event, EventSink, OwnedEvent};
use crate::machine::Feeder;
use crate::parse::TreeBuilder;

pub use rescribe_format_api::Handler;

/// Chunk-driven parser that returns the full AST on finish.
pub struct BatchParser {
    feeder: Feeder,
    tree: TreeBuilder,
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
            tree: TreeBuilder::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.tree);
    }

    pub fn finish(mut self) -> (BbcodeDoc, Vec<Diagnostic>) {
        let len = self.feeder.finish(&mut self.tree);
        self.tree.finish(len)
    }
}

struct HandlerSink<H>(H);

impl<'s, H: Handler<OwnedEvent>> EventSink<'s> for HandlerSink<H> {
    fn event(&mut self, event: Event<'s>) {
        self.0.handle(event.into_owned());
    }
}

/// Chunk-driven parser that delivers events to a [`Handler`] as soon as they
/// are certain.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    sink: HandlerSink<H>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::new(),
            sink: HandlerSink(handler),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    /// Parse what is left and close everything that is still open.
    pub fn finish(mut self) {
        self.feeder.finish(&mut self.sink);
    }
}

/// [`StreamingParser`] with a closure as its handler.
pub struct BatchSink<F: FnMut(OwnedEvent)>(StreamingParser<F>);

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink(StreamingParser::new(callback))
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.0.feed(chunk);
    }

    pub fn finish(self) {
        self.0.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Tag;

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let input = "[QUOTE=\"a]b\" post_id=1]İ[b]x\r\n\r\n\r\n\r\n  y[/b][/quote]\r\n[code lang=a]\r\n[/b]\r\n[/Code]\
                     [list type=a\n start=\"2\"][*]a[*][img]\nhttp://x/ [/img][img src=x /][/list][url]no\n[url]y[b][/url]\
                     [hr][/hr][hr][color=a b=c]\n \n\n[h1]a\n\nb [/color][/h1][b see. [icode]open";
        let expected: Vec<_> = crate::events(input).map(|e| e.into_owned()).collect();
        let (doc, diagnostics) = crate::parse(input);
        for size in 1..input.len() {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|e| events.push(e));
            let mut batch = BatchParser::new();
            for chunk in input.as_bytes().chunks(size) {
                parser.feed(chunk);
                batch.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, expected, "chunks of {size}");
            let (batch_doc, batch_diagnostics) = batch.finish();
            assert_eq!(format!("{batch_doc:?}"), format!("{doc:?}"));
            assert_eq!(batch_diagnostics, diagnostics);
        }
    }

    #[test]
    fn events_arrive_before_the_block_ends() {
        let events = std::cell::RefCell::new(Vec::new());
        let mut parser = StreamingParser::new(|e| events.borrow_mut().push(e));
        parser.feed(b"[quote]first line\n");
        assert_eq!(
            *events.borrow(),
            [
                OwnedEvent::StartBlockquote {
                    tag: Tag::default()
                },
                OwnedEvent::StartParagraph,
                OwnedEvent::Text("first line".into()),
            ]
        );
        parser.finish();
    }
}
