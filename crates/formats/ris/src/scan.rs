//! The RIS state machine shared by `parse`, `events` and `StreamingParser`.
//!
//! RIS is line-based: a line starting `XX  - ` opens a field, any other
//! non-blank line continues the open one. A field is therefore only complete
//! when the next tagged line or the end of input is seen. Positions are
//! offsets into the buffer passed to [`Scanner::advance`].

use crate::ast::LineEnding;
use std::borrow::Cow;

const BOM: &[u8] = b"\xef\xbb\xbf";

/// Whether `line` starts with a tag: `[A-Z][A-Z0-9]`, two spaces, a hyphen,
/// and a space or the end of the line (editors strip the space of `ER  - `).
pub(crate) fn is_tagged(line: &[u8]) -> bool {
    matches!(
        line,
        [b'A'..=b'Z', b'A'..=b'Z' | b'0'..=b'9', b' ', b' ', b'-']
            | [
                b'A'..=b'Z',
                b'A'..=b'Z' | b'0'..=b'9',
                b' ',
                b' ',
                b'-',
                b' ',
                ..
            ]
    )
}

/// Whether `tag` can name a field; `TY` and `ER` delimit entries.
pub(crate) fn is_field_tag(tag: &str) -> bool {
    matches!(tag.as_bytes(), [b'A'..=b'Z', b'A'..=b'Z' | b'0'..=b'9'])
        && !matches!(tag, "TY" | "ER")
}

fn is_blank(line: &[u8]) -> bool {
    line.iter().all(|b| matches!(b, b' ' | b'\t'))
}

/// Decode a value, normalizing the line breaks inside it to `\n`.
pub(crate) fn decode(raw: &[u8]) -> Cow<'_, str> {
    let text = String::from_utf8_lossy(raw);
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RawField {
    /// Start of the field's first line.
    pub start: usize,
    pub tag: Option<[u8; 2]>,
    pub value_start: usize,
    /// End of the last non-blank line, or of the first line.
    pub end: usize,
}

pub(crate) trait Sink {
    fn start_document(&mut self, bom: bool, line_ending: LineEnding);
    fn stray(&mut self, start: usize, end: usize);
    fn start_entry(&mut self, start: usize, type_start: usize, end: usize);
    fn field(&mut self, field: RawField);
    /// `end` is the end of the `ER` line, or `None` if there is none.
    fn end_entry(&mut self, end: Option<usize>);
    fn end_document(&mut self);
    /// Blank lines within an entry that are not part of a value. Not a
    /// construct: always followed by one in the same `advance`.
    fn blank_lines(&mut self, _start: usize, _end: usize) {}
}

#[derive(Clone, Copy)]
struct Line {
    end: usize,
    next: usize,
    ending: LineEnding,
}

enum Phase {
    DocumentStart,
    Body,
    Done,
}

pub(crate) struct Scanner {
    phase: Phase,
    /// Start of the current line.
    pos: usize,
    /// Where to resume looking for the current line's end.
    scanned: usize,
    in_entry: bool,
    field: Option<RawField>,
    /// Start of the blank lines directly before `pos` in an entry.
    blank_start: Option<usize>,
    line_ending: Option<LineEnding>,
    /// Whether a line ended differently from the first one.
    mixed_line_endings: bool,
}

impl Scanner {
    pub fn new() -> Self {
        Scanner {
            phase: Phase::DocumentStart,
            pos: 0,
            scanned: 0,
            in_entry: false,
            field: None,
            blank_start: None,
            line_ending: None,
            mixed_line_endings: false,
        }
    }

    pub fn mixed_line_endings(&self) -> bool {
        self.mixed_line_endings
    }

    /// Forget everything before the open field; the caller removes that many
    /// bytes from the front of its buffer.
    pub fn compact(&mut self) -> usize {
        let consumed = self.field.map_or(self.pos, |f| f.start);
        self.pos -= consumed;
        self.scanned -= consumed;
        self.blank_start = self.blank_start.map(|start| start.saturating_sub(consumed));
        if let Some(field) = &mut self.field {
            field.start = 0;
            field.value_start -= consumed;
            field.end -= consumed;
        }
        consumed
    }

    /// Report the next construct to `sink`. `false` if more input is needed
    /// (`!eof`) or the document has ended.
    pub fn advance<S: Sink>(&mut self, buf: &[u8], eof: bool, sink: &mut S) -> bool {
        match self.phase {
            Phase::DocumentStart => {
                let bom = buf.starts_with(BOM);
                let Some(line) = self.line(buf, eof) else {
                    return false;
                };
                self.phase = Phase::Body;
                if bom {
                    self.pos = BOM.len();
                }
                sink.start_document(bom, line.ending);
                true
            }
            Phase::Body => self.body(buf, eof, sink),
            Phase::Done => false,
        }
    }

    fn body<S: Sink>(&mut self, buf: &[u8], eof: bool, sink: &mut S) -> bool {
        while self.pos < buf.len() {
            let Some(line) = self.line(buf, eof) else {
                return false;
            };
            let start = self.pos;
            let text = &buf[start..line.end];
            if is_blank(text) {
                if self.in_entry && self.blank_start.is_none() {
                    self.blank_start = Some(start);
                }
                self.next_line(line);
                continue;
            }
            if !is_tagged(text) {
                self.blank_start = None;
                self.next_line(line);
                if let Some(field) = &mut self.field {
                    field.end = line.end;
                } else if self.in_entry {
                    self.field = Some(RawField {
                        start,
                        tag: None,
                        value_start: start,
                        end: line.end,
                    });
                } else {
                    sink.stray(start, line.end);
                    return true;
                }
                continue;
            }
            if let Some(blank_start) = self.blank_start.take() {
                sink.blank_lines(blank_start, start);
            }
            // The line is looked at again after each of these returns.
            if let Some(field) = self.field.take() {
                sink.field(field);
                return true;
            }
            let value_start = (start + 6).min(line.end);
            match (&text[..2], self.in_entry) {
                (b"TY", true) => {
                    self.in_entry = false;
                    sink.end_entry(None);
                    return true;
                }
                (b"TY", false) => {
                    self.next_line(line);
                    self.in_entry = true;
                    sink.start_entry(start, value_start, line.end);
                    return true;
                }
                (b"ER", true) => {
                    self.in_entry = false;
                    // An `ER` with a value is kept whole as a stray line.
                    if !is_blank(&buf[value_start..line.end]) {
                        sink.end_entry(None);
                        return true;
                    }
                    self.next_line(line);
                    sink.end_entry(Some(line.end));
                    return true;
                }
                (_, false) => {
                    self.next_line(line);
                    sink.stray(start, line.end);
                    return true;
                }
                (_, true) => {
                    self.next_line(line);
                    self.field = Some(RawField {
                        start,
                        tag: Some([text[0], text[1]]),
                        value_start,
                        end: line.end,
                    });
                }
            }
        }
        if !eof {
            return false;
        }
        if let Some(field) = self.field.take() {
            sink.field(field);
            return true;
        }
        if std::mem::take(&mut self.in_entry) {
            sink.end_entry(None);
            return true;
        }
        self.phase = Phase::Done;
        sink.end_document();
        true
    }

    fn next_line(&mut self, line: Line) {
        if line.next > line.end {
            let first = *self.line_ending.get_or_insert(line.ending);
            self.mixed_line_endings |= line.ending != first;
        }
        self.pos = line.next;
        self.scanned = line.next;
    }

    /// The line starting at `pos`. Leaves `scanned` at its end, so looking at
    /// the same line again costs nothing.
    fn line(&mut self, buf: &[u8], eof: bool) -> Option<Line> {
        while !matches!(buf.get(self.scanned), None | Some(b'\r' | b'\n')) {
            self.scanned += 1;
        }
        let end = self.scanned;
        let ending = match (buf.get(end), buf.get(end + 1)) {
            (None, _) if !eof => return None,
            (Some(b'\r'), None) if !eof => return None,
            (Some(b'\r'), Some(b'\n')) => LineEnding::CrLf,
            (Some(b'\r'), _) => LineEnding::Cr,
            _ => LineEnding::Lf,
        };
        Some(Line {
            end,
            next: (end + ending.as_str().len()).min(buf.len()),
            ending,
        })
    }
}
