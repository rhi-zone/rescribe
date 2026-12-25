//! Chunk-driven parsing: feed input in pieces of any size.
//!
//! Both parsers hold only the bytes of the event that isn't finished yet: text
//! up to the next control character, or an escape sequence. That is at most the
//! chunk just fed and about 64 KiB. Longer text and control strings are delivered
//! in parts. Any other escape sequence that long is malformed: its first 64 KiB
//! are a raw escape, and what follows is read as text.
//!
//! ```
//! use ansi_fmt::OwnedEvent;
//! use ansi_fmt::batch::StreamingParser;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"\x1b[1mHel");
//! p.feed(b"lo\x1b[0m");
//! p.finish();
//! assert_eq!(events.len(), 3);
//! ```

use crate::ast::{AnsiDoc, Diagnostic};
use crate::events::{EventSink, OwnedEvent};
use crate::parse::AstBuilder;
use crate::scan::Scanner;

pub use rescribe_format_api::Handler;

/// Chunk-driven parser that returns the AST on finish.
#[derive(Debug, Default)]
pub struct BatchParser {
    unfinished: Vec<u8>,
    builder: AstBuilder,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.unfinished.extend_from_slice(chunk);
        let consumed = self.builder.advance(&self.unfinished, false);
        self.unfinished.drain(..consumed);
    }

    pub fn finish(mut self) -> (AnsiDoc, Vec<Diagnostic>) {
        self.builder.advance(&self.unfinished, true);
        self.builder.finish()
    }
}

/// Chunk-driven parser that passes each event to a [`Handler`] as soon as its
/// end is known.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    unfinished: Vec<u8>,
    scanner: Scanner,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            unfinished: Vec::new(),
            scanner: Scanner::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.unfinished.extend_from_slice(chunk);
        self.advance(false);
    }

    pub fn finish(mut self) {
        self.advance(true);
    }

    fn advance(&mut self, eof: bool) {
        let mut consumed = 0;
        while let Some((event, len)) =
            EventSink::scan(&mut self.scanner, &self.unfinished[consumed..], eof)
        {
            self.handler.handle(event.into_owned());
            consumed += len;
        }
        self.unfinished.drain(..consumed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{StringKind, StringPart};
    use crate::events::{Event, events};
    use crate::parse::parse;
    use crate::scan::MAX_PENDING;

    const SAMPLE: &str = "é日本\x1b[1;38:2::1:2:3mb\r\n\rc\x1b]8;;http://é\x1b\\x\x1b]8;;\x07\
        \x1b[ q\x1b(B\x1bP1$r\x1b\\\x1b]0;unterminated\x1b[3";

    #[test]
    fn chunk_boundaries_do_not_show() {
        let mut input = SAMPLE.as_bytes().to_vec();
        input.splice(3..3, *b"\xff\xe6\x97");
        let expected: Vec<OwnedEvent> = events(&input).map(|e| e.into_owned()).collect();
        for size in 1..=input.len() {
            let mut streamed = Vec::new();
            let mut p = StreamingParser::new(|e| streamed.push(e));
            let mut batch = BatchParser::new();
            for chunk in input.chunks(size) {
                p.feed(chunk);
                batch.feed(chunk);
            }
            p.finish();
            assert_eq!(streamed, expected, "chunks of {size}");
            assert_eq!(batch.finish(), parse(&input), "chunks of {size}");
        }
    }

    /// Feed `prefix`, then `filler` for well past the limit, checking all along
    /// that what the parser holds is bounded.
    fn feed_endlessly(prefix: &str, filler: &str) {
        let filler = filler.repeat(1000);
        let mut input = prefix.as_bytes().to_vec();
        let mut streamed = Vec::new();
        let mut p = StreamingParser::new(|e| streamed.push(e));
        let mut batch = BatchParser::new();
        p.feed(prefix.as_bytes());
        batch.feed(prefix.as_bytes());
        while input.len() < 3 * MAX_PENDING {
            input.extend_from_slice(filler.as_bytes());
            p.feed(filler.as_bytes());
            batch.feed(filler.as_bytes());
            let limit = MAX_PENDING + filler.len();
            assert!(p.unfinished.len() <= limit, "{prefix:?}");
            assert!(batch.unfinished.len() <= limit, "{prefix:?}");
        }
        p.finish();
        let expected: Vec<OwnedEvent> = events(&input).map(|e| e.into_owned()).collect();
        assert!(streamed == expected, "{prefix:?}");
        let (doc, diagnostics) = batch.finish();
        assert!((doc.clone(), diagnostics) == parse(&input), "{prefix:?}");
        assert!(crate::emit::emit(&doc) == input, "{prefix:?}");
    }

    #[test]
    fn nothing_is_held_back_without_limit() {
        for prefix in ["\x1b]", "\x1bP", "\x1bX", "\x1b^", "\x1b_", ""] {
            feed_endlessly(prefix, "text\n");
            feed_endlessly(prefix, "é");
        }
        feed_endlessly("\x1b[", "1;");
        feed_endlessly("\x1b[", " ");
        feed_endlessly("\x1b", " ");
    }

    #[test]
    fn a_stray_introducer_does_not_hide_the_text_after_it() {
        let line = "a line of a log\n";
        let input = format!("\x1b]{}", line.repeat(MAX_PENDING / line.len() - 1));
        let events: Vec<_> = events(input.as_bytes()).collect();
        assert_eq!(events[0], Event::RawEscape("\x1b]".into()));
        assert!(matches!(&events[1], Event::Text { text, .. } if text == "a line of a log"));
    }

    #[test]
    fn a_long_control_string_comes_in_parts() {
        for (introducer, kind) in [
            (']', StringKind::Osc),
            ('P', StringKind::Dcs),
            ('X', StringKind::Sos),
            ('^', StringKind::Pm),
            ('_', StringKind::Apc),
        ] {
            let parts = |input: &str| -> Vec<(usize, StringPart)> {
                events(input.as_bytes())
                    .filter_map(|e| match e {
                        Event::ControlString {
                            kind: found,
                            data,
                            part,
                        } => {
                            assert_eq!(found, kind);
                            Some((data.len(), part))
                        }
                        _ => None,
                    })
                    .collect()
            };
            let data = |len: usize| format!("\x1b{introducer}{}", "q".repeat(len - 2));
            assert_eq!(
                parts(&format!("{}\x1b\\", data(MAX_PENDING))),
                [(MAX_PENDING + 2, StringPart::Whole)]
            );
            assert_eq!(
                parts(&format!("{}\x1b\\", data(2 * MAX_PENDING + 1))),
                [
                    (MAX_PENDING, StringPart::First),
                    (MAX_PENDING, StringPart::Middle),
                    (3, StringPart::Last),
                ]
            );
            // Cut short, by the end or by another escape sequence.
            let expected = [(MAX_PENDING, StringPart::First), (1, StringPart::Last)];
            assert_eq!(parts(&data(MAX_PENDING + 1)), expected);
            assert_eq!(
                parts(&format!("{}\x1b[0m", data(MAX_PENDING + 1))),
                expected
            );
        }
    }

    #[test]
    fn events_arrive_before_finish() {
        let count = std::cell::Cell::new(0);
        let mut p = StreamingParser::new(|_| count.set(count.get() + 1));
        p.feed(b"one\ntwo");
        assert_eq!(count.get(), 2);
        p.finish();
        assert_eq!(count.get(), 3);
    }
}
