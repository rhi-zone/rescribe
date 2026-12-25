//! Streaming writer: turns events into Haddock markup as they arrive.
//!
//! ```
//! use haddock_fmt::{Event, Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(Event::StartHeading { level: 1 });
//! w.write_event(Event::Text("Hello".into()));
//! w.write_event(Event::EndHeading);
//! assert_eq!(w.finish(), b"= Hello\n");
//! ```

use std::io::{self, Write};

use crate::emitter::Emitter;
use crate::events::Event;

/// Pending output is passed on at this size even within a block.
const FLUSH_SIZE: usize = 4096;

/// Streaming Haddock writer.
///
/// It passes output on at the end of each block, and within long ones. What it
/// holds is final only later: open inline markup, text after a `[` that nothing
/// closes yet, and tables, whose column widths depend on all rows.
pub struct Writer<W: Write> {
    sink: W,
    emitter: Emitter,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, FLUSH_SIZE)
    }

    /// Reserve `capacity` bytes for pending output.
    pub fn with_capacity(sink: W, capacity: usize) -> Self {
        let mut emitter = Emitter::default();
        emitter.out.reserve(capacity);
        Writer {
            sink,
            emitter,
            error: None,
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        self.emitter.event(event);
        let out = &self.emitter.out;
        if self.emitter.is_settled() && (out.ends_with('\n') || out.len() >= FLUSH_SIZE) {
            self.flush();
        }
    }

    /// The first error of the sink. Nothing is written after it.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Write the remaining output and return the sink.
    pub fn finish(mut self) -> W {
        self.emitter.finish();
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        if self.error.is_none() {
            self.error = self.sink.write_all(self.emitter.out.as_bytes()).err();
        }
        self.emitter.out.clear();
    }
}
