//! Chunk-driven MultiMarkdown parser.

use crate::events::{EventIter, OwnedEvent};

pub use rescribe_format_api::Handler;

/// Chunked parser for MultiMarkdown.
///
/// **It buffers the whole input**: pulldown-cmark, which `commonmark-fmt` wraps,
/// needs all of it as one `&str`, so every event is delivered by
/// [`finish`](StreamingParser::finish). If the input is in memory anyway, use
/// [`events`](crate::events::events) instead.
///
/// ```
/// use multimarkdown_fmt::{OwnedEvent, StreamingParser};
///
/// let mut events = Vec::new();
/// let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
/// parser.feed(b"Title: Do");
/// parser.feed(b"c\n\nText\n");
/// parser.finish();
/// assert_eq!(events.len(), 8);
/// ```
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    buf: Vec<u8>,
    handler: H,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            buf: Vec::new(),
            handler,
        }
    }

    /// Append a chunk of input. Chunks may split characters.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Parse the input and deliver its events. Invalid UTF-8 becomes U+FFFD.
    pub fn finish(mut self) {
        for event in EventIter::from_bytes(&self.buf) {
            self.handler.handle(event.into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_do_not_matter() {
        let input = "Title: Döc\n\nSee[p. 23][#Doe:2006] h\\[ere.\n".as_bytes();
        let expected: Vec<OwnedEvent> = EventIter::from_bytes(input)
            .map(|e| e.into_owned())
            .collect();
        for size in [1, 7, input.len()] {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|e| events.push(e));
            for chunk in input.chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(events, expected);
        }
    }
}
