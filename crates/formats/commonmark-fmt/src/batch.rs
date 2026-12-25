//! Chunk-driven CommonMark parser.
//!
//! ```no_run
//! use commonmark_fmt::batch::StreamingParser;
//! use commonmark_fmt::events::OwnedEvent;
//!
//! let mut collected = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| collected.push(ev));
//! p.feed(b"# Hello\n\n");
//! p.feed(b"A paragraph.\n");
//! p.finish();
//! ```

use crate::events::{EventIter, OwnedEvent};
use crate::options::Extensions;

pub use rescribe_format_api::Handler;

/// Chunked parser for CommonMark.
///
/// **It buffers the whole input**: pulldown-cmark needs all of it as one
/// `&str`, so every event is delivered by [`finish`](StreamingParser::finish).
/// If the input is in memory anyway, use
/// [`events`](crate::events::events) instead.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    buf: Vec<u8>,
    handler: H,
    extensions: Extensions,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        Self::with_extensions(handler, Extensions::COMPILED)
    }

    /// Like [`StreamingParser::new`], recognizing only the given extensions.
    /// [`Extensions::missing`] tells which of them are not compiled in.
    pub fn with_extensions(handler: H, extensions: Extensions) -> Self {
        StreamingParser {
            buf: Vec::new(),
            handler,
            extensions,
        }
    }

    /// Append a chunk of input. Chunks may split characters.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Parse the input and deliver its events. Invalid UTF-8 becomes U+FFFD.
    pub fn finish(mut self) {
        for event in EventIter::from_bytes(&self.buf, self.extensions) {
            self.handler.handle(event.into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{OwnedEvent, events_str};

    #[test]
    fn test_batch_parser_basic() {
        let mut evs: Vec<OwnedEvent> = Vec::new();
        let mut p = StreamingParser::new(|ev| evs.push(ev));
        p.feed(b"# Hello\n\nA paragraph.\n");
        p.finish();
        assert!(
            evs.iter()
                .any(|e| matches!(e, OwnedEvent::StartHeading { level: 1, .. }))
        );
        assert!(evs.iter().any(|e| matches!(e, OwnedEvent::StartParagraph)));
    }

    #[test]
    fn test_batch_parser_split_chunks() {
        let mut evs: Vec<OwnedEvent> = Vec::new();
        let mut p = StreamingParser::new(|ev| evs.push(ev));
        for b in b"# Title\n\nContent here.\n" {
            p.feed(std::slice::from_ref(b));
        }
        p.finish();
        assert!(
            evs.iter()
                .any(|e| matches!(e, OwnedEvent::StartHeading { level: 1, .. }))
        );
        assert!(evs.iter().any(|e| matches!(e, OwnedEvent::StartParagraph)));
    }

    #[test]
    fn test_batch_matches_events_iter() {
        let input = b"# Hello\n\nA paragraph.\n";

        let direct: Vec<OwnedEvent> = events_str(std::str::from_utf8(input).unwrap())
            .map(|e| e.into_owned())
            .collect();

        let mut batch: Vec<OwnedEvent> = Vec::new();
        let mut p = StreamingParser::new(|ev| batch.push(ev));
        p.feed(&input[..9]);
        p.feed(&input[9..]);
        p.finish();

        assert_eq!(direct, batch);
    }

    #[test]
    fn test_batch_invalid_utf8() {
        let mut evs: Vec<OwnedEvent> = Vec::new();
        let mut p = StreamingParser::new(|ev| evs.push(ev));
        p.feed(b"a\xff");
        p.finish();
        assert!(evs.contains(&OwnedEvent::Text("a\u{fffd}".into())));
    }
}
