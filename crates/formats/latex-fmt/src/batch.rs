//! `StreamingParser`: the reader for input that arrives in chunks.
//!
//! It keeps only what the state machine may still have to read: the token
//! the last chunk ended in, plus open constructs and definitions. The longest
//! tokens are a math span (at most a paragraph) and a line of text or of a
//! `verbatim` body. Events don't depend on where chunks end.

use crate::events::{Event, EventSink, OwnedEvent};
use crate::structure::Machine;
use rescribe_format_api::Handler;

pub struct StreamingParser<H> {
    handler: H,
    machine: Machine,
    window: String,
    /// Start of a character whose remaining bytes haven't arrived.
    partial: Vec<u8>,
    /// Window length below which reading isn't tried again. Doubling it when
    /// a token is incomplete keeps rescans linear in the token's length.
    retry_at: usize,
    started: bool,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            machine: Machine::new(),
            window: String::new(),
            partial: Vec::new(),
            retry_at: 0,
            started: false,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.start();
        if self.partial.is_empty() {
            self.decode(chunk);
        } else {
            let mut bytes = std::mem::take(&mut self.partial);
            bytes.extend_from_slice(chunk);
            self.decode(&bytes);
        }
        if self.window.len() >= self.retry_at {
            self.read(false);
        }
    }

    pub fn finish(mut self) {
        self.start();
        if !self.partial.is_empty() {
            self.window.push(char::REPLACEMENT_CHARACTER);
        }
        self.read(true);
        self.handler.handle(Event::EndDocument);
    }

    fn start(&mut self) {
        if !self.started {
            self.started = true;
            self.handler.handle(Event::StartDocument);
        }
    }

    /// Appends `bytes` to the window with the replacements
    /// `String::from_utf8_lossy` makes on the whole input.
    fn decode(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            self.window.push_str(chunk.valid());
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            let may_continue = chunks.peek().is_none()
                && std::str::from_utf8(invalid).is_err_and(|e| e.error_len().is_none());
            if may_continue {
                self.partial = invalid.to_vec();
            } else {
                self.window.push(char::REPLACEMENT_CHARACTER);
            }
        }
    }

    fn read(&mut self, eof: bool) {
        let handler = &mut self.handler;
        let mut sink = EventSink(|event: Event<'_>| handler.handle(event.into_owned()));
        while let Ok(true) = self.machine.step(&self.window, eof, &mut sink) {}
        let consumed = self.machine.consumed();
        self.window.drain(..consumed);
        self.machine.advance_window(consumed);
        self.retry_at = self.window.len() * 2;
    }
}

#[cfg(all(test, feature = "reader-streaming"))]
mod tests {
    use super::*;
    use crate::events::events;
    use std::cell::RefCell;

    fn collect(input: &[u8], chunk_len: usize) -> Vec<OwnedEvent> {
        let out = RefCell::new(Vec::new());
        let mut parser = StreamingParser::new(|event| out.borrow_mut().push(event));
        for chunk in input.chunks(chunk_len) {
            parser.feed(chunk);
        }
        parser.finish();
        out.into_inner()
    }

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let inputs: &[&[u8]] = &[
            b"",
            b"a\r\n\r\nb\\foo\r\n c%d\n\ne",
            "é👩\u{200d}👧\\é \\verb|é|".as_bytes(),
            b"a\xffb\xe2\x82c\xe2\x82",
            b"\\newcommand{\\g}[2][x]{#1#2}\\g % c\n [a] b \\g  c \\g",
            b"\\begin {verbatim}\\end{verb\\end{verbatim} $a$$b$ $$c$$ $d",
            b"\\begin{verbatim}\na\r\n\\end{verb\n\nb\\end{verbatim}\\begin{verbatim*}x\n",
            b"\\newcommand{\\g}[1][]{}\\g[$a]b$]~\\newcommand\\a@b[1]{#1}\\def\\@cd#1{}\\def\\@",
            b"\\def\\a#1{\\def\\b##1{x}}\\a{\\b y}{\\begin{z}",
        ];
        for input in inputs {
            let expected: Vec<_> = events(input).map(Event::into_owned).collect();
            for chunk_len in 1..=input.len().max(1) {
                assert_eq!(collect(input, chunk_len), expected, "chunks of {chunk_len}");
            }
        }
    }

    #[test]
    fn window_does_not_grow_with_the_input() {
        let mut parser = StreamingParser::new(|_| {});
        for _ in 0..1000 {
            parser.feed(b"\\begin{a}some text {b} $c$\n\n\\end{a}");
            assert!(parser.window.len() < 100);
        }
        parser.feed(b"\\begin{verbatim}");
        for _ in 0..1000 {
            parser.feed(b"a line of code\n");
            assert!(parser.window.len() < 100);
        }
        parser.finish();
    }
}
