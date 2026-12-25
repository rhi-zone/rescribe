//! The TSV state machine shared by `parse`, `events` and `StreamingParser`.
//!
//! Every byte is examined once: when the buffer ends inside a field, the
//! scanner remembers where it stopped and resumes there with more input.
//! Positions are offsets into the buffer passed to [`Scanner::advance`].

use crate::ast::LineEnding;

const BOM: &[u8] = b"\xef\xbb\xbf";

pub(crate) trait Sink {
    fn start_document(&mut self, bom: bool);
    fn start_row(&mut self, start: usize);
    fn field(&mut self, start: usize, end: usize);
    fn end_row(&mut self, ending: LineEnding, end: usize);
    fn end_document(&mut self);
}

enum Phase {
    DocumentStart,
    RowStart,
    Field,
    RowEnd,
    Done,
}

pub(crate) struct Scanner {
    phase: Phase,
    /// Start of the first construct not yet reported.
    start: usize,
    /// Next byte to examine; `start <= pos`.
    pos: usize,
}

impl Scanner {
    pub fn new() -> Self {
        Scanner {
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
        consumed
    }

    /// Report the next construct to `sink`. `false` if more input is needed
    /// (`!eof`) or the document has ended.
    pub fn advance<S: Sink>(&mut self, buf: &[u8], eof: bool, sink: &mut S) -> bool {
        match self.phase {
            Phase::DocumentStart => {
                let bom = buf.starts_with(BOM);
                if !bom && !eof && BOM.starts_with(buf) {
                    return false;
                }
                self.advance_to(if bom { BOM.len() } else { 0 });
                self.phase = Phase::RowStart;
                sink.start_document(bom);
                true
            }
            Phase::RowStart => {
                if self.pos < buf.len() {
                    self.phase = Phase::Field;
                    sink.start_row(self.pos);
                    true
                } else if eof {
                    self.phase = Phase::Done;
                    sink.end_document();
                    true
                } else {
                    false
                }
            }
            Phase::Field => {
                while !matches!(buf.get(self.pos), None | Some(b'\t' | b'\r' | b'\n')) {
                    self.pos += 1;
                }
                let next = buf.get(self.pos);
                if next.is_none() && !eof {
                    return false;
                }
                let (start, end) = (self.start, self.pos);
                if next == Some(&b'\t') {
                    self.advance_to(end + 1);
                } else {
                    self.advance_to(end);
                    self.phase = Phase::RowEnd;
                }
                sink.field(start, end);
                true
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
                true
            }
            Phase::Done => false,
        }
    }

    fn advance_to(&mut self, pos: usize) {
        self.start = pos;
        self.pos = pos;
    }
}
