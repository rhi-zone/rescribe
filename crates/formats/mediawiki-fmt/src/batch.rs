//! Chunk-driven MediaWiki parsers.
//!
//! ```
//! use mediawiki_fmt::batch::StreamingParser;
//! use mediawiki_fmt::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"== Head");
//! p.feed(b"ing ==\n");
//! p.finish();
//! assert_eq!(events[0], OwnedEvent::StartHeading { level: 2 });
//! ```

use crate::ast::{Diagnostic, MediawikiDoc, Span};
use crate::block::Parser;
use crate::event_sink::{EventSink, ToEvents};
use crate::events::{Event, OwnedEvent};
use crate::lex::Src;
use crate::parse::TreeBuilder;
use crate::sink::Sink;

pub use rescribe_format_api::Handler;

/// The input not yet consumed, and the parser reading it.
#[derive(Default)]
struct Feeder {
    buf: Vec<u8>,
    /// Offset of `buf[0]` in the document.
    base: usize,
    /// End of the last complete line received.
    lines_end: usize,
    parser: Parser,
}

impl Feeder {
    fn feed<S: for<'a> Sink<'a>>(&mut self, chunk: &[u8], sink: &mut S) {
        let received = self.base + self.buf.len();
        self.buf.extend_from_slice(chunk);
        let Some(newline) = chunk.iter().rposition(|&c| c == b'\n') else {
            return;
        };
        self.lines_end = received + newline + 1;
        self.run(self.lines_end, false, sink);
        // Moving the rest only once it is the smaller part keeps the total
        // work linear.
        let done = self.parser.needed_from() - self.base;
        if done * 2 >= self.buf.len() {
            self.buf.drain(..done);
            self.base += done;
        }
    }

    fn finish<S: for<'a> Sink<'a>>(&mut self, sink: &mut S) -> usize {
        let end = self.base + self.buf.len();
        self.run(end, true, sink);
        end
    }

    fn run<S: for<'a> Sink<'a>>(&mut self, limit: usize, eof: bool, sink: &mut S) {
        let src = Src::new(&self.buf, self.base);
        while self.parser.step(src, limit, eof, sink) {}
    }
}

/// Chunked parser that delivers events to a [`Handler`] as blocks complete.
///
/// It keeps the unfinished leaf block (paragraph, code block) and the unfinished
/// line, and nothing else of the input. A `{{`, comment, `<ref>` or extension
/// tag is unfinished until its closer arrives. If none ever does, everything
/// after it is kept until [`finish`](StreamingParser::finish): only the end of
/// the input shows that it was plain text.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    feeder: Feeder,
    sink: ToEvents<HandlerSink<H>>,
}

struct HandlerSink<H>(H);

impl<'a, H: Handler<OwnedEvent>> EventSink<'a> for HandlerSink<H> {
    fn event(&mut self, event: Event<'a>, _span: Span) {
        self.0.handle(event.into_owned());
    }
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            feeder: Feeder::default(),
            sink: ToEvents(HandlerSink(handler)),
        }
    }

    /// Feed a chunk, which may end anywhere, even inside a character.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.sink);
    }

    /// Signal the end of the input and deliver the remaining events.
    pub fn finish(mut self) {
        self.feeder.finish(&mut self.sink);
    }
}

/// Chunked parser that returns the AST. It builds the tree as input arrives
/// and does not keep the input.
#[derive(Default)]
pub struct BatchParser {
    feeder: Feeder,
    tree: TreeBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.feeder.feed(chunk, &mut self.tree);
    }

    pub fn finish(mut self) -> (MediawikiDoc, Vec<Diagnostic>) {
        let len = self.feeder.finish(&mut self.tree);
        self.tree.finish(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "== Título ==\n\nText <ref>a\n\nb</ref> ''x''\r\nmore\n* a\n** b\n{|\n! H\n|-\n| ü || {{t|\n|}}\n|}\n<!-- c\n -->\n<pre>\n x\n</pre>\n<nowiki> {{ open\n\nlast";

    #[test]
    fn chunking_does_not_matter() {
        let whole: Vec<OwnedEvent> = crate::events(SAMPLE).map(Event::into_owned).collect();
        for size in [1, 2, 7, SAMPLE.len()] {
            let mut streamed = Vec::new();
            let mut p = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            SAMPLE.as_bytes().chunks(size).for_each(|c| p.feed(c));
            p.finish();
            assert_eq!(whole, streamed, "chunk size {size}");
        }
    }

    #[test]
    fn batch_parser_equals_parse() {
        let mut p = BatchParser::new();
        SAMPLE.as_bytes().chunks(3).for_each(|c| p.feed(c));
        assert_eq!(p.finish(), crate::parse_str(SAMPLE));
    }

    #[test]
    fn events_arrive_before_finish() {
        let mut seen = 0;
        let mut p = StreamingParser::new(|_: OwnedEvent| seen += 1);
        p.feed(b"one\n\ntwo\n");
        drop(p);
        assert_eq!(seen, 3);
    }

    #[test]
    fn a_comment_between_rows_does_not_hold_the_table() {
        let mut p = StreamingParser::new(|_: OwnedEvent| {});
        p.feed(b"{|\n<!-- c -->\n");
        for _ in 0..1000 {
            p.feed(b"|-\n| cell\n");
        }
        assert!(p.feeder.buf.len() < 100);
    }

    #[test]
    fn consumed_input_is_dropped() {
        let mut p = StreamingParser::new(|_: OwnedEvent| {});
        for _ in 0..1000 {
            p.feed(b"* item\n\nparagraph\n\n");
        }
        assert!(p.feeder.buf.len() < 100);
    }
}
