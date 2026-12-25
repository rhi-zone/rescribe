//! Event-driven writer.

use crate::ast::{Delimiter, LineEnding};
use crate::events::Event;
use std::io::{self, Write};

/// Writes each event to the sink as it arrives.
///
/// After an I/O error nothing more is written; [`Writer::try_finish`] reports
/// the error, [`Writer::finish`] ignores it.
pub struct Writer<W: Write> {
    sink: W,
    delimiter: Delimiter,
    /// Nothing has been written yet, so a leading U+FEFF would read as a BOM.
    at_start: bool,
    cells_in_row: usize,
    /// The only cell of the row so far is empty and not written yet: whether
    /// it needs quotes depends on whether another cell follows.
    pending_empty: bool,
    /// The previous row had no line ending; it needs one if a row follows.
    unterminated: bool,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            delimiter: Delimiter::COMMA,
            at_start: true,
            cells_in_row: 0,
            pending_empty: false,
            unterminated: false,
            error: None,
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument { delimiter, bom } => {
                self.delimiter = delimiter;
                if bom {
                    self.put("\u{feff}");
                }
            }
            Event::StartRow => {
                if std::mem::take(&mut self.unterminated) {
                    self.put("\n");
                }
                self.cells_in_row = 0;
            }
            Event::Cell { value, quoted } => self.cell(&value, quoted),
            Event::EndRow { line_ending } => {
                let blank = self.cells_in_row == 0;
                if std::mem::take(&mut self.pending_empty) {
                    self.put("\"\"");
                }
                if line_ending == LineEnding::None && !blank {
                    self.unterminated = true;
                } else if line_ending == LineEnding::None {
                    self.put("\n");
                } else {
                    self.put(line_ending.as_str());
                }
            }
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

    fn cell(&mut self, value: &str, quoted: bool) {
        self.pending_empty = false;
        if self.cells_in_row > 0 {
            let delimiter = [self.delimiter.as_byte()];
            self.put_bytes(&delimiter);
        }
        self.cells_in_row += 1;
        if quoted || self.needs_quotes(value) {
            self.put("\"");
            for (i, part) in value.split('"').enumerate() {
                if i > 0 {
                    self.put("\"\"");
                }
                self.put(part);
            }
            self.put("\"");
        } else if value.is_empty() && self.cells_in_row == 1 {
            self.pending_empty = true;
        } else {
            self.put(value);
        }
    }

    fn needs_quotes(&self, value: &str) -> bool {
        let delimiter = self.delimiter.as_byte();
        value.starts_with('"')
            || (self.at_start && value.starts_with('\u{feff}'))
            || value
                .bytes()
                .any(|b| b == delimiter || matches!(b, b'\r' | b'\n'))
    }

    fn put(&mut self, s: &str) {
        self.put_bytes(s.as_bytes());
    }

    fn put_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || self.error.is_some() {
            return;
        }
        self.at_start = false;
        self.error = self.sink.write_all(bytes).err();
    }
}
