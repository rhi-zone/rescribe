//! Chunk-driven readers.
//!
//! Both collect the whole input before parsing it: `typst-syntax` has no
//! chunk-fed parser. (`typst_syntax::Source::edit` reparses around an edit of
//! a tree that exists already; appending chunk by chunk would revisit the
//! unfinished end of the document each time.) This is one of the two
//! exceptions from incremental `feed` listed in this repository's CLAUDE.md.
//! Events are still delivered one by one, without collecting them first.
//!
//! ```
//! use typst_fmt::{Event, StreamingParser};
//!
//! let mut headings = 0;
//! let mut parser = StreamingParser::new(|event: Event<'static>| {
//!     if let Event::StartHeading { .. } = event {
//!         headings += 1;
//!     }
//! });
//! parser.feed(b"= He");
//! parser.feed(b"llo\n");
//! parser.finish();
//! assert_eq!(headings, 1);
//! ```

use crate::ast::Diagnostic;
#[cfg(feature = "reader-ast")]
use crate::ast::TypstDoc;
use crate::events::{Event, EventSink};
use crate::walk::Walker;

pub use rescribe_format_api::Handler;

#[cfg(feature = "reader-ast")]
#[derive(Default)]
pub struct BatchParser {
    buf: Vec<u8>,
}

#[cfg(feature = "reader-ast")]
impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    pub fn finish(self) -> (TypstDoc, Vec<Diagnostic>) {
        crate::parse::parse_bytes(&self.buf)
    }
}

/// Chunk-driven parser that passes events to a handler.
pub struct StreamingParser<H: Handler<Event<'static>>> {
    buf: Vec<u8>,
    handler: H,
}

impl<H: Handler<Event<'static>>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            buf: Vec::new(),
            handler,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Parse the input and deliver all events.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        let mut walker = Walker::from_bytes(&self.buf);
        let diagnostics = walker.diagnostics();
        let mut sink = EventSink {
            ends: &mut Vec::new(),
            emit: |event: Event<'_>| self.handler.handle(event.into_owned()),
        };
        while walker.step(&mut sink) {}
        diagnostics
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;

    #[test]
    fn chunks_do_not_matter() {
        let input = "= Tïtle\n\nHello *world*.\n\n- one\n- two\n";
        let expected: Vec<_> = crate::events_str(input).collect();
        for size in 1..input.len() {
            let mut events = Vec::new();
            let mut parser = StreamingParser::new(|e| events.push(e));
            for chunk in input.as_bytes().chunks(size) {
                parser.feed(chunk);
            }
            assert!(parser.finish().is_empty());
            assert_eq!(events, expected);
        }
    }
}
