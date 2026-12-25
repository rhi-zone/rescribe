//! Chunk-driven readers.
//!
//! Input arrives through `feed()` in chunks of any size; a chunk may end anywhere, even inside a
//! UTF-8 character. Each line is parsed as soon as it is complete, so the parser itself holds one
//! line plus the open list and quote levels.
//!
//! ```no_run
//! use vimwiki_fmt::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"= Hello =\n\nA para");
//! parser.feed(b"graph.\n");
//! parser.finish();
//! ```

use crate::ast::{Diagnostic, Span, VimwikiDoc};
use crate::block::Reader;
use crate::events::{Event, OwnedEvent};
use crate::parse::TreeBuilder;
use crate::sink::{EventSink, Sink};

pub use rescribe_format_api::Handler;

#[derive(Default)]
struct ChunkReader {
    /// Input from the start of the first incomplete line.
    buf: Vec<u8>,
    reader: Reader,
}

impl ChunkReader {
    fn feed<S: for<'x> Sink<'x>>(&mut self, chunk: &[u8], sink: &mut S) {
        self.buf.extend_from_slice(chunk);
        self.advance(false, sink);
    }

    fn advance<S: for<'x> Sink<'x>>(&mut self, eof: bool, sink: &mut S) {
        let mut consumed = 0;
        while let Some(n) = self.reader.step(&self.buf[consumed..], eof, sink) {
            consumed += n;
        }
        self.buf.drain(..consumed);
    }

    fn finish<S: for<'x> Sink<'x>>(&mut self, sink: &mut S) {
        self.advance(true, sink);
        self.reader.finish(sink);
    }
}

/// Chunked parser that delivers events to a [`Handler`] as lines complete.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    chunks: ChunkReader,
    handler: H,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            chunks: ChunkReader::default(),
            handler,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let handler = &mut self.handler;
        let mut sink = EventSink(|event: Event<'_>, _: Span| handler.handle(event.into_owned()));
        self.chunks.feed(chunk, &mut sink);
    }

    /// Diagnostics since the last call. They accumulate until taken.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        self.chunks.reader.take_diagnostics()
    }

    /// Parse what is left, close every open construct, and return the remaining diagnostics.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        let handler = &mut self.handler;
        let mut sink = EventSink(|event: Event<'_>, _: Span| handler.handle(event.into_owned()));
        self.chunks.finish(&mut sink);
        self.chunks.reader.take_diagnostics()
    }
}

/// Like [`StreamingParser`], but also passes the source range of each event, as
/// [`EventIter::span`](crate::events::EventIter::span) gives it.
pub struct SpannedParser<F: FnMut(OwnedEvent, Span)> {
    chunks: ChunkReader,
    callback: F,
}

impl<F: FnMut(OwnedEvent, Span)> SpannedParser<F> {
    pub fn new(callback: F) -> Self {
        SpannedParser {
            chunks: ChunkReader::default(),
            callback,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let callback = &mut self.callback;
        let mut sink = EventSink(|event: Event<'_>, span| callback(event.into_owned(), span));
        self.chunks.feed(chunk, &mut sink);
    }

    /// Diagnostics since the last call. They accumulate until taken.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        self.chunks.reader.take_diagnostics()
    }

    /// Parse what is left, close every open construct, and return the remaining diagnostics.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        let callback = &mut self.callback;
        let mut sink = EventSink(|event: Event<'_>, span| callback(event.into_owned(), span));
        self.chunks.finish(&mut sink);
        self.chunks.reader.take_diagnostics()
    }
}

/// Chunked parser that builds the AST as lines complete.
#[derive(Default)]
pub struct BatchParser {
    chunks: ChunkReader,
    builder: TreeBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.chunks.feed(chunk, &mut self.builder);
    }

    pub fn finish(mut self) -> (VimwikiDoc, Vec<Diagnostic>) {
        self.chunks.finish(&mut self.builder);
        let len = self.chunks.reader.offset();
        (
            self.builder.into_doc(len),
            self.chunks.reader.take_diagnostics(),
        )
    }
}

/// [`StreamingParser`] over a plain callback.
pub struct BatchSink<F: FnMut(OwnedEvent)>(StreamingParser<F>);

impl<F: FnMut(OwnedEvent)> BatchSink<F> {
    pub fn new(callback: F) -> Self {
        BatchSink(StreamingParser::new(callback))
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.0.feed(chunk);
    }

    /// Diagnostics since the last call. They accumulate until taken.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        self.0.take_diagnostics()
    }

    pub fn finish(self) -> Vec<Diagnostic> {
        self.0.finish()
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    const SAMPLE: &str = "= Títle =\n\npara *b* <br> TODO\nmore\n%title t\n\n* a\n  - [X] b\n\n  back\n| x |\n\n\
        > q\n>\n> r\n\n{{{py\na\n\n}}}\nT:: d\n:: e\nx %%+ one\ntwo +%% y\n{{$%align%\nz\n}}$\n";

    fn stream(input: &[u8], size: usize) -> Vec<OwnedEvent> {
        let mut events = Vec::new();
        let mut parser = StreamingParser::new(|event| events.push(event));
        for chunk in input.chunks(size) {
            parser.feed(chunk);
        }
        parser.finish();
        events
    }

    #[test]
    fn streaming_equals_events_for_every_chunk_size() {
        let expected: Vec<OwnedEvent> = crate::events::events(SAMPLE)
            .map(Event::into_owned)
            .collect();
        for size in 1..=SAMPLE.len() {
            assert_eq!(
                stream(SAMPLE.as_bytes(), size),
                expected,
                "chunk size {size}"
            );
        }
    }

    #[test]
    fn spans_equal_those_of_events() {
        let mut iter = crate::events::events(SAMPLE);
        let mut expected = Vec::new();
        while let Some(event) = iter.next() {
            expected.push((event.into_owned(), iter.span()));
        }
        let mut actual = Vec::new();
        let mut parser = SpannedParser::new(|event, span| actual.push((event, span)));
        for chunk in SAMPLE.as_bytes().chunks(3) {
            parser.feed(chunk);
        }
        parser.finish();
        assert_eq!(actual, expected);
    }

    #[test]
    fn open_comment_streams_line_by_line() {
        let count = std::cell::Cell::new(0);
        let mut parser = StreamingParser::new(|_: OwnedEvent| count.set(count.get() + 1));
        parser.feed(b"%%+ a\nb\nc\n");
        assert_eq!(count.get(), 4);
        assert_eq!(parser.finish().len(), 1);
    }

    #[test]
    fn events_arrive_before_finish() {
        let count = std::cell::Cell::new(0);
        let mut parser = StreamingParser::new(|_: OwnedEvent| count.set(count.get() + 1));
        parser.feed(b"= Hello =\n");
        assert_eq!(count.get(), 3);
        parser.finish();
    }

    #[test]
    fn batch_parser_equals_parse() {
        let mut parser = BatchParser::new();
        for chunk in SAMPLE.as_bytes().chunks(5) {
            parser.feed(chunk);
        }
        assert_eq!(parser.finish(), crate::parse::parse(SAMPLE));
    }
}
