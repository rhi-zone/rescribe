//! Text gathered from several lines, with the way back to source offsets.

use crate::ast::Span;
use std::borrow::Cow;

#[derive(Clone, Copy)]
struct Segment {
    at: usize,
    len: usize,
    src: usize,
    /// Differs from `len` only for a U+FFFD that replaces invalid UTF-8.
    src_len: usize,
}

/// One input line without its line ending.
pub(crate) struct Line<'l> {
    pub text: Cow<'l, str>,
    pub start: usize,
    /// Source offset of the line ending.
    pub end: usize,
    /// Empty if the line is valid UTF-8 and so maps to the source directly.
    segments: Vec<Segment>,
}

impl<'l> Line<'l> {
    pub fn new(bytes: &'l [u8], start: usize) -> Self {
        let end = start + bytes.len();
        if let Ok(text) = std::str::from_utf8(bytes) {
            return Line {
                text: Cow::Borrowed(text),
                start,
                end,
                segments: Vec::new(),
            };
        }
        let mut text = String::with_capacity(bytes.len());
        let mut segments = Vec::new();
        let mut src = start;
        for chunk in bytes.utf8_chunks() {
            for (part, src_len) in [
                (chunk.valid(), chunk.valid().len()),
                ("\u{FFFD}", chunk.invalid().len()),
            ] {
                if src_len > 0 {
                    segments.push(Segment {
                        at: text.len(),
                        len: part.len(),
                        src,
                        src_len,
                    });
                    text.push_str(part);
                    src += src_len;
                }
            }
        }
        Line {
            text: Cow::Owned(text),
            start,
            end,
            segments,
        }
    }

    pub fn is_lossy(&self) -> bool {
        !self.segments.is_empty()
    }

    /// Source offset of byte `i` of the text.
    pub fn src(&self, i: usize) -> usize {
        if self.segments.is_empty() {
            return self.start + i;
        }
        if i >= self.text.len() {
            return self.end;
        }
        map_start(&self.segments, i)
    }
}

fn find(segments: &[Segment], i: usize) -> Option<&Segment> {
    let after = segments.partition_point(|s| s.at <= i);
    segments.get(after.checked_sub(1)?)
}

fn map_start(segments: &[Segment], i: usize) -> usize {
    match find(segments, i) {
        Some(s) if s.len == s.src_len => s.src + (i - s.at),
        Some(s) => s.src,
        None => 0,
    }
}

#[derive(Default)]
pub(crate) struct Content {
    pub text: String,
    segments: Vec<Segment>,
}

impl Content {
    pub fn clear(&mut self) {
        self.text.clear();
        self.segments.clear();
    }

    fn add(&mut self, text: &str, src: usize, src_len: usize) {
        if text.is_empty() {
            return;
        }
        let at = self.text.len();
        self.text.push_str(text);
        self.segments.push(Segment {
            at,
            len: text.len(),
            src,
            src_len,
        });
    }

    pub fn push_newline(&mut self, src: usize) {
        self.add("\n", src, 1);
    }

    pub fn push_line(&mut self, line: &Line<'_>, from: usize, to: usize) {
        if line.segments.is_empty() {
            self.add(&line.text[from..to], line.start + from, to - from);
            return;
        }
        for s in &line.segments {
            let a = from.max(s.at);
            let z = to.min(s.at + s.len);
            if a < z {
                if s.len == s.src_len {
                    self.add(&line.text[a..z], s.src + (a - s.at), z - a);
                } else {
                    self.add(&line.text[a..z], s.src, s.src_len);
                }
            }
        }
    }

    /// Append a range of another content.
    pub fn push_from(&mut self, other: &Content, from: usize, to: usize) {
        if from < to {
            let span = other.span(from, to);
            self.add(&other.text[from..to], span.start, span.end - span.start);
        }
    }

    /// The source range of the text range `from..to`.
    pub fn span(&self, from: usize, to: usize) -> Span {
        let start = map_start(&self.segments, from);
        let end = match to.checked_sub(1).and_then(|last| {
            let s = find(&self.segments, last)?;
            Some(if s.len == s.src_len {
                s.src + (last - s.at) + 1
            } else {
                s.src + s.src_len
            })
        }) {
            Some(end) => end.max(start),
            None => start,
        };
        Span::new(start, end)
    }
}
