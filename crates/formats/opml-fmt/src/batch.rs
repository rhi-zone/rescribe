//! Readers for input that arrives in chunks.

use crate::ast::{Diagnostic, OpmlDoc};
use crate::encoding::Chunks;
use crate::events::{EventReader, OwnedEvent};
use crate::parse::Builder;

pub use rescribe_format_api::Handler;

/// Builds the AST while the input arrives. Of the input itself only an
/// unfinished token is kept.
#[derive(Default)]
pub struct BatchParser {
    builder: Builder,
    chunks: Chunks,
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let builder = &mut self.builder;
        self.chunks.feed(chunk, |window| builder.read(window));
    }

    pub fn finish(mut self) -> (OpmlDoc, Vec<Diagnostic>) {
        self.chunks.finish(|window| {
            self.builder.read(window);
        });
        self.builder.finish()
    }
}

/// Passes events to a [`Handler`] while the input arrives, keeping only an
/// unfinished token and the stack of open elements.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    reader: EventReader,
    chunks: Chunks,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            reader: EventReader::default(),
            chunks: Chunks::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        let (reader, handler) = (&mut self.reader, &mut self.handler);
        self.chunks.feed(chunk, |window| {
            while let Some(event) = reader.next(window) {
                handler.handle(event.into_owned());
            }
            reader.cursor.advance_window()
        });
    }

    pub fn finish(mut self) -> Vec<Diagnostic> {
        self.chunks.finish(|window| {
            while let Some(event) = self.reader.next(window) {
                self.handler.handle(event.into_owned());
            }
        });
        self.reader.diagnostics
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventIter;

    const INPUT: &[u8] = b"\xEF\xBB\xBF<?xml version=\"1.0\"?>\n<!-- c -->\n<opml version=\"2.0\">\
        <head><title>T &amp; <![CDATA[<x>]]> <u</title></head>\r\n<body>\
        <outline text=\"a &gt; b\"><outline text='c'/></body></opml> </x> <!-- open";

    #[test]
    fn chunking_does_not_matter() {
        let expected: Vec<_> = EventIter::new(INPUT).map(|e| e.into_owned()).collect();
        let (doc, diagnostics) = crate::parse::parse(INPUT);
        for size in 1..INPUT.len() {
            let mut events = Vec::new();
            let mut streaming = StreamingParser::new(|e| events.push(e));
            let mut batch = BatchParser::new();
            for chunk in INPUT.chunks(size) {
                streaming.feed(chunk);
                batch.feed(chunk);
            }
            assert_eq!(streaming.finish(), diagnostics, "chunks of {size}");
            assert_eq!(events, expected, "chunks of {size}");
            assert_eq!(batch.finish(), (doc.clone(), diagnostics.clone()));
        }
    }

    #[test]
    fn utf16_reads_like_utf8() {
        let text = std::str::from_utf8(&INPUT[3..]).unwrap();
        let text = text.replace('c', "\u{E9}\u{1F600}");
        let (plain, _) = crate::parse::parse(text.as_bytes());
        for big_endian in [true, false] {
            let mut input = Vec::new();
            for unit in text.encode_utf16() {
                input.extend_from_slice(&match big_endian {
                    true => unit.to_be_bytes(),
                    false => unit.to_le_bytes(),
                });
            }
            let (doc, diagnostics) = crate::parse::parse(&input);
            assert_eq!(doc.strip_spans(), plain.strip_spans());
            assert_eq!(doc.span.end, input.len());
            let expected: Vec<_> = EventIter::new(&input).map(|e| e.into_owned()).collect();
            for size in [1, 2, 3, 7, 1000] {
                let mut events = Vec::new();
                let mut streaming = StreamingParser::new(|e| events.push(e));
                let mut batch = BatchParser::new();
                for chunk in input.chunks(size) {
                    streaming.feed(chunk);
                    batch.feed(chunk);
                }
                assert_eq!(streaming.finish(), diagnostics, "chunks of {size}");
                assert_eq!(events, expected, "chunks of {size}");
                assert_eq!(batch.finish(), (doc.clone(), diagnostics.clone()));
            }
        }
    }

    #[test]
    fn keeps_only_the_unfinished_token() {
        let mut count = 0;
        let mut parser = StreamingParser::new(|_| count += 1);
        parser.feed(b"<opml version=\"2.0\"><body><outline text=\"A\"/><outl");
        assert_eq!(parser.chunks.pending, b"<outl");
        drop(parser);
        assert_eq!(count, 4);
    }
}
