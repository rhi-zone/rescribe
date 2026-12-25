//! Event-driven writer.

use crate::ast::LineEnding;
use crate::events::Event;
use std::io::{self, Write};

/// Writes each event to the sink as it arrives.
///
/// After an I/O error nothing more is written; [`Writer::try_finish`] reports
/// the error, [`Writer::finish`] ignores it.
pub struct Writer<W: Write> {
    sink: W,
    first_cell: bool,
    /// Whether the row has any bytes. A row without needs a line ending to
    /// exist at all.
    row_has_bytes: bool,
    /// The previous row had no line ending; it needs one if a row follows.
    unterminated: bool,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            first_cell: true,
            row_has_bytes: false,
            unterminated: false,
            error: None,
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument { bom } => {
                if bom {
                    self.put("\u{feff}");
                }
            }
            Event::StartRow => {
                if std::mem::take(&mut self.unterminated) {
                    self.put("\n");
                }
                self.first_cell = true;
                self.row_has_bytes = false;
            }
            Event::Cell { value } => {
                if !std::mem::take(&mut self.first_cell) {
                    self.put("\t");
                }
                for (i, part) in value.split(['\t', '\r', '\n']).enumerate() {
                    if i > 0 {
                        self.put(" ");
                    }
                    self.put(part);
                }
            }
            Event::EndRow { line_ending } => match line_ending {
                LineEnding::None if self.row_has_bytes => self.unterminated = true,
                LineEnding::None => self.put("\n"),
                _ => self.put(line_ending.as_str()),
            },
            Event::EndDocument => {}
        }
    }

    /// Return the sink, ignoring any I/O error.
    pub fn finish(self) -> W {
        self.sink
    }

    /// Return the sink, or the first I/O error.
    pub fn try_finish(self) -> io::Result<W> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }

    fn put(&mut self, s: &str) {
        if s.is_empty() || self.error.is_some() {
            return;
        }
        self.row_has_bytes = true;
        self.error = self.sink.write_all(s.as_bytes()).err();
    }
}
