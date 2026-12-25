//! Event-driven writer.

use crate::ast::LineEnding;
use crate::events::Event;
use crate::scan::{is_field_tag, is_tagged};
use std::io::{self, Write};

/// Writes each event to the sink as it arrives.
///
/// Every entry ends with an `ER  - ` line and a blank line. A field whose tag RIS
/// cannot hold (such as `DOI`, or `ER`, which would end the entry) becomes an
/// `N1` note starting with the tag and a colon.
///
/// After an I/O error
/// nothing more is written; [`Writer::try_finish`] reports the error,
/// [`Writer::finish`] ignores it.
pub struct Writer<W: Write> {
    sink: W,
    line_ending: LineEnding,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            line_ending: LineEnding::default(),
            error: None,
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument { bom, line_ending } => {
                self.line_ending = line_ending;
                if bom {
                    self.put("\u{feff}");
                }
            }
            Event::Stray(text) => {
                for line in lines(&text) {
                    // Would open an entry.
                    if line.starts_with("TY") && is_tagged(line.as_bytes()) {
                        self.put(" ");
                    }
                    self.put(line);
                    self.newline();
                }
            }
            Event::StartEntry { entry_type } => {
                self.put("TY  - ");
                for (i, line) in lines(&entry_type).enumerate() {
                    if i > 0 {
                        self.put(" ");
                    }
                    self.put(line);
                }
                self.newline();
            }
            Event::Field { tag, value } => {
                if is_field_tag(&tag) {
                    self.put(&tag);
                    self.put("  - ");
                } else if !tag.is_empty() {
                    self.put("N1  - ");
                    self.put(&tag.replace(['\r', '\n'], " "));
                    self.put(": ");
                }
                for (i, line) in lines(&value).enumerate() {
                    // Would open another field.
                    if (i > 0 || tag.is_empty()) && is_tagged(line.as_bytes()) {
                        self.put(" ");
                    }
                    self.put(line);
                    self.newline();
                }
            }
            Event::EndEntry => {
                self.put("ER  - ");
                self.newline();
                self.newline();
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

    fn newline(&mut self) {
        self.put(self.line_ending.as_str());
    }

    fn put(&mut self, s: &str) {
        if self.error.is_none() {
            self.error = self.sink.write_all(s.as_bytes()).err();
        }
    }
}

/// The lines of `text`; unlike [`str::lines`], a lone CR also ends one and an
/// empty text is one line.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
}
