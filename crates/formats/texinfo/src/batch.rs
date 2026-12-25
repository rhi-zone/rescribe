//! Parsers for input that arrives in chunks.
//!
//! ```
//! use texinfo::{OwnedEvent, StreamingParser};
//!
//! let mut events = Vec::new();
//! let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
//! parser.feed(b"@chapter He");
//! parser.feed(b"llo\n");
//! parser.finish();
//! assert_eq!(events.len(), 3);
//! ```

use crate::ast::{Diagnostic, TexinfoDoc};
use crate::events::{Event, OwnedEvent};
use crate::parse::Machine;
use crate::sink::EventSink;

pub use rescribe_format_api::Handler;

/// Builds the AST from chunks. Keeps all input until [`finish`](BatchParser::finish).
#[derive(Default)]
pub struct BatchParser {
    buf: Vec<u8>,
}

impl BatchParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    pub fn finish(self) -> (TexinfoDoc, Vec<Diagnostic>) {
        crate::parse::parse_bytes(&self.buf)
    }
}

/// Delivers events to a [`Handler`] as each line is completed.
///
/// Holds the unfinished line and the parser's open constructs. The events are those of
/// [`events`](crate::events::events), however the input is divided into chunks. Neither reports
/// diagnostics; [`parse`](crate::parse::parse) does.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    handler: H,
    machine: Machine,
    /// The unfinished line.
    line: Vec<u8>,
    /// Offset in the input of the line being read.
    pos: usize,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            handler,
            machine: Machine::default(),
            line: Vec::new(),
            pos: 0,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        for part in chunk.split_inclusive(|&b| b == b'\n') {
            let complete = part.ends_with(b"\n");
            if complete && self.line.is_empty() {
                self.read_line(part);
                continue;
            }
            self.line.extend_from_slice(part);
            if complete {
                let mut line = std::mem::take(&mut self.line);
                self.read_line(&line);
                line.clear();
                self.line = line;
            }
        }
    }

    pub fn finish(mut self) {
        let line = std::mem::take(&mut self.line);
        if !line.is_empty() {
            self.read_line(&line);
        }
        let handler = &mut self.handler;
        self.machine.finish(&mut EventSink(|event: Event<'_>| {
            handler.handle(event.into_owned())
        }));
    }

    fn read_line(&mut self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        let handler = &mut self.handler;
        let sink = &mut EventSink(|event: Event<'_>| handler.handle(event.into_owned()));
        self.machine.line(&text, self.pos, sink);
        self.pos += line.len();
    }
}
