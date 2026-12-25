//! The CSV state machine shared by `parse`, `events` and `StreamingParser`.
//!
//! Every byte is examined once: when the buffer ends inside a field, the
//! scanner remembers where it stopped and resumes there with more input.
//! Positions are offsets into the buffer passed to [`Scanner::advance`].

use crate::ast::{Delimiter, LineEnding};
use std::borrow::Cow;

const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Debug, Clone, Copy)]
pub(crate) struct RawField {
    pub start: usize,
    pub end: usize,
    quoted: bool,
    /// Position of the closing quote.
    close: Option<usize>,
    has_escape: bool,
}

pub(crate) struct Decoded<'a> {
    pub value: Cow<'a, str>,
    pub quoted: bool,
    /// What was wrong with the quoting.
    pub quoting: Option<Problem>,
    pub invalid_utf8: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Problem {
    Unclosed,
    TextAfter,
    Stray,
}

impl RawField {
    pub fn decode<'a>(&self, buf: &'a [u8]) -> Decoded<'a> {
        let raw = &buf[self.start..self.end];
        let mut quoting = None;
        let bytes: Cow<'a, [u8]> = if self.quoted {
            let close = self.close.unwrap_or(self.end);
            let inner = &buf[self.start + 1..close];
            // Text between the closing quote and the delimiter belongs to the
            // field, as in Python's and Excel's readers.
            let tail = self.close.map_or(&[][..], |c| &buf[c + 1..self.end]);
            if self.close.is_none() {
                quoting = Some(Problem::Unclosed);
            } else if !tail.is_empty() {
                quoting = Some(Problem::TextAfter);
            }
            if tail.is_empty() && !self.has_escape {
                Cow::Borrowed(inner)
            } else {
                let mut out = Vec::with_capacity(inner.len() + tail.len());
                let mut rest = inner.iter();
                while let Some(&b) = rest.next() {
                    out.push(b);
                    if b == b'"' {
                        rest.next();
                    }
                }
                out.extend_from_slice(tail);
                Cow::Owned(out)
            }
        } else {
            if raw.contains(&b'"') {
                quoting = Some(Problem::Stray);
            }
            Cow::Borrowed(raw)
        };
        let value = match bytes {
            Cow::Borrowed(b) => String::from_utf8_lossy(b),
            Cow::Owned(b) => Cow::Owned(match String::from_utf8(b) {
                Ok(s) => s,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            }),
        };
        Decoded {
            value,
            quoted: self.quoted,
            quoting,
            invalid_utf8: std::str::from_utf8(raw).is_err(),
        }
    }
}

pub(crate) trait Sink {
    fn start_document(&mut self, bom: bool);
    fn start_row(&mut self, start: usize);
    fn field(&mut self, field: RawField);
    fn end_row(&mut self, ending: LineEnding, end: usize);
    fn end_document(&mut self);
}

#[derive(Clone, Copy)]
enum Phase {
    DocumentStart,
    RowStart,
    /// At the first field, where a line ending means a blank line.
    FirstField,
    Field(FieldState),
    RowEnd,
    Done,
}

#[derive(Clone, Copy)]
enum FieldState {
    Start,
    Bare,
    Quoted { has_escape: bool },
    AfterQuote { close: usize, has_escape: bool },
}

pub(crate) struct Scanner {
    delimiter: u8,
    phase: Phase,
    /// Start of the first construct not yet reported.
    start: usize,
    /// Next byte to examine; `start <= pos`.
    pos: usize,
}

impl Scanner {
    pub fn new(delimiter: Delimiter) -> Self {
        Scanner {
            delimiter: delimiter.as_byte(),
            phase: Phase::DocumentStart,
            start: 0,
            pos: 0,
        }
    }

    /// Forget the reported prefix; the caller removes that many bytes from
    /// the front of its buffer.
    pub fn compact(&mut self) -> usize {
        let consumed = self.start;
        self.pos -= consumed;
        self.start = 0;
        if let Phase::Field(FieldState::AfterQuote { close, .. }) = &mut self.phase {
            *close -= consumed;
        }
        consumed
    }

    /// Report the next construct to `sink`. `false` if more input is needed
    /// (`!eof`) or the document has ended.
    pub fn advance<S: Sink>(&mut self, buf: &[u8], eof: bool, sink: &mut S) -> bool {
        loop {
            match self.phase {
                Phase::DocumentStart => {
                    let bom = buf.starts_with(BOM);
                    if !bom && !eof && BOM.starts_with(buf) {
                        return false;
                    }
                    self.advance_to(if bom { BOM.len() } else { 0 });
                    self.phase = Phase::RowStart;
                    sink.start_document(bom);
                    return true;
                }
                Phase::RowStart => {
                    if self.pos < buf.len() {
                        self.phase = Phase::FirstField;
                        sink.start_row(self.pos);
                        return true;
                    }
                    if !eof {
                        return false;
                    }
                    self.phase = Phase::Done;
                    sink.end_document();
                    return true;
                }
                Phase::FirstField => {
                    self.phase = if matches!(buf[self.pos], b'\r' | b'\n') {
                        Phase::RowEnd
                    } else {
                        Phase::Field(FieldState::Start)
                    };
                }
                Phase::Field(state) => {
                    let Some(field) = self.scan_field(state, buf, eof) else {
                        return false;
                    };
                    self.start = self.pos;
                    if self.pos < buf.len() && buf[self.pos] == self.delimiter {
                        self.advance_to(self.pos + 1);
                        self.phase = Phase::Field(FieldState::Start);
                    } else {
                        self.phase = Phase::RowEnd;
                    }
                    sink.field(field);
                    return true;
                }
                Phase::RowEnd => {
                    let ending = match (buf.get(self.pos), buf.get(self.pos + 1)) {
                        (Some(b'\n'), _) => LineEnding::Lf,
                        (Some(_), Some(b'\n')) => LineEnding::CrLf,
                        (Some(_), None) if !eof => return false,
                        (Some(_), _) => LineEnding::Cr,
                        (None, _) => LineEnding::None,
                    };
                    self.advance_to(self.pos + ending.as_str().len());
                    self.phase = Phase::RowStart;
                    sink.end_row(ending, self.pos);
                    return true;
                }
                Phase::Done => return false,
            }
        }
    }

    fn advance_to(&mut self, pos: usize) {
        self.start = pos;
        self.pos = pos;
    }

    /// Scan up to the delimiter or line ending after the current field. When
    /// the buffer runs out first, saves the state and returns `None`.
    fn scan_field(&mut self, mut state: FieldState, buf: &[u8], eof: bool) -> Option<RawField> {
        while let Some(&b) = buf.get(self.pos) {
            match state {
                FieldState::Start => {
                    if b == b'"' {
                        self.pos += 1;
                        state = FieldState::Quoted { has_escape: false };
                    } else {
                        state = FieldState::Bare;
                    }
                }
                FieldState::Bare | FieldState::AfterQuote { .. } => {
                    if b == self.delimiter || matches!(b, b'\r' | b'\n') {
                        return Some(self.field(state));
                    }
                    self.pos += 1;
                }
                FieldState::Quoted { has_escape } => {
                    if b != b'"' {
                        self.pos += 1;
                    } else if self.pos + 1 == buf.len() && !eof {
                        break;
                    } else if buf.get(self.pos + 1) == Some(&b'"') {
                        self.pos += 2;
                        state = FieldState::Quoted { has_escape: true };
                    } else {
                        state = FieldState::AfterQuote {
                            close: self.pos,
                            has_escape,
                        };
                        self.pos += 1;
                    }
                }
            }
        }
        if eof {
            return Some(self.field(state));
        }
        self.phase = Phase::Field(state);
        None
    }

    fn field(&self, state: FieldState) -> RawField {
        let (quoted, close, has_escape) = match state {
            FieldState::Start | FieldState::Bare => (false, None, false),
            FieldState::Quoted { has_escape } => (true, None, has_escape),
            FieldState::AfterQuote { close, has_escape } => (true, Some(close), has_escape),
        };
        RawField {
            start: self.start,
            end: self.pos,
            quoted,
            close,
            has_escape,
        }
    }
}
