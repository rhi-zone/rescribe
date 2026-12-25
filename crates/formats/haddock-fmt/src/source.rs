//! Access to source text by absolute byte offset.

use std::borrow::Cow;

use crate::ast::Span;

/// The part of the source that starts at byte offset `base`.
#[derive(Clone, Copy)]
pub(crate) struct Src<'s> {
    pub text: &'s str,
    pub base: usize,
}

impl<'s> Src<'s> {
    pub fn get(&self, span: Span) -> &'s str {
        &self.text[span.start - self.base..span.end - self.base]
    }
}

/// Haskell's `isSpace`, which differs from `char::is_whitespace` in U+0085,
/// U+2028 and U+2029.
pub(crate) fn is_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t'..='\r'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

pub(crate) fn is_blank(s: &str) -> bool {
    s.chars().all(is_space)
}

/// Length in bytes of the leading white space.
pub(crate) fn indent_len(s: &str) -> usize {
    s.len() - s.trim_start_matches(is_space).len()
}

pub(crate) fn trim_span(src: Src, span: Span) -> Span {
    let text = src.get(span);
    let start = span.start + indent_len(text);
    let end = span.start + text.trim_end_matches(is_space).len();
    Span::new(start, end.max(start))
}

/// Maps offsets in a passage assembled from several lines to source offsets.
pub(crate) struct SourceMap {
    /// (offset in the passage, source offset) of each contiguous piece.
    pieces: Vec<(usize, usize)>,
}

impl SourceMap {
    fn at(&self, offset: usize) -> usize {
        let i = self.pieces.partition_point(|p| p.0 <= offset).max(1) - 1;
        let (from, to) = self.pieces[i];
        to + (offset - from)
    }

    pub fn span(&self, start: usize, end: usize) -> Span {
        let first = self.at(start);
        // An end offset belongs to the piece of the byte before it.
        let last = if end > start {
            self.at(end - 1) + 1
        } else {
            first
        };
        Span::new(first, last)
    }
}

/// Join lines with `\n`, borrowing if they are contiguous in the source.
pub(crate) fn join_lines<'s>(src: Src<'s>, lines: &[Span]) -> (Cow<'s, str>, SourceMap) {
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return (
            Cow::Borrowed(""),
            SourceMap {
                pieces: vec![(0, 0)],
            },
        );
    };
    if lines.windows(2).all(|w| w[1].start == w[0].end + 1) {
        return (
            Cow::Borrowed(src.get(Span::new(first.start, last.end))),
            SourceMap {
                pieces: vec![(0, first.start)],
            },
        );
    }
    let mut text = String::new();
    let mut pieces = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        pieces.push((text.len(), line.start));
        text.push_str(src.get(*line));
    }
    (Cow::Owned(text), SourceMap { pieces })
}

/// Line ranges, without the line breaks `\n` or `\r\n`.
pub(crate) struct Lines<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Lines<'a> {
    pub fn new(text: &'a str) -> Self {
        Self::starting_at(text, 0)
    }

    pub fn starting_at(text: &'a str, at: usize) -> Self {
        Lines { text, at }
    }

    /// Start of the next line.
    pub fn offset(&self) -> usize {
        self.at
    }
}

impl Iterator for Lines<'_> {
    type Item = Span;

    fn next(&mut self) -> Option<Span> {
        let start = self.at;
        let rest = &self.text[start..];
        if rest.is_empty() {
            return None;
        }
        let len = rest.find('\n').unwrap_or(rest.len());
        self.at = (start + len + 1).min(self.text.len());
        Some(Span::new(start, start + trim_cr(&rest[..len]).len()))
    }
}

pub(crate) fn trim_cr(line: &str) -> &str {
    line.trim_end_matches('\r')
}

/// Result lines of an example, with `<BLANKLINE>` decoded.
pub(crate) fn example_result(src: Src, lines: &[Span]) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let lines: Vec<&str> = lines
        .iter()
        .map(|&line| match src.get(line) {
            "<BLANKLINE>" => "",
            line => line,
        })
        .collect();
    Some(lines.join("\n"))
}
