//! One source line: slices and spans of it, and the line as it reads without its `%%+ … +%%`
//! comments.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use crate::ast::Span;

pub(crate) const COMMENT_OPEN: &[u8] = b"%%+";
pub(crate) const COMMENT_CLOSE: &[u8] = b"+%%";

/// Vim's default `tabstop`, which vimwiki uses to measure list indentation.
const TAB_WIDTH: usize = 8;

pub(crate) fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r')
}

pub(crate) fn find(src: &[u8], from: usize, end: usize, pattern: &[u8]) -> Option<usize> {
    src.get(from..end)?
        .windows(pattern.len())
        .position(|w| w == pattern)
        .map(|p| from + p)
}

/// A line of the input, without its terminator.
pub(crate) struct Source<'l, 'a> {
    pub(crate) text: &'l str,
    /// `text` as a slice of the input; `None` when invalid UTF-8 had to be replaced.
    input: Option<&'a str>,
    /// Offset of the line in the input.
    base: usize,
    /// Pairs of equivalent offsets in the line (repaired, original), one after each replacement.
    anchors: Vec<(usize, usize)>,
}

impl<'a> Source<'a, 'a> {
    pub(crate) fn new(text: &'a str, base: usize) -> Self {
        Source {
            text,
            input: Some(text),
            base,
            anchors: Vec::new(),
        }
    }
}

impl<'l, 'a> Source<'l, 'a> {
    pub(crate) fn repaired(text: &'l str, base: usize, anchors: Vec<(usize, usize)>) -> Self {
        Source {
            text,
            input: None,
            base,
            anchors,
        }
    }

    pub(crate) fn slice(&self, range: Range<usize>) -> Cow<'a, str> {
        match self.input {
            Some(input) => Cow::Borrowed(&input[range]),
            None => Cow::Owned(self.text[range].to_string()),
        }
    }

    /// Offset in the input of a position in the line.
    pub(crate) fn position(&self, at: usize) -> usize {
        self.base
            + match self.anchors.partition_point(|a| a.0 <= at) {
                0 => at,
                n => self.anchors[n - 1].1 + (at - self.anchors[n - 1].0),
            }
    }

    pub(crate) fn span(&self, range: Range<usize>) -> Span {
        Span::new(self.position(range.start), self.position(range.end))
    }

    /// `range` without the blanks at its ends.
    fn trim(&self, range: Range<usize>) -> Range<usize> {
        let text = self.text[range.clone()].trim_end_matches(is_blank);
        let start = range.start + (text.len() - text.trim_start_matches(is_blank).len());
        start..range.start + text.len()
    }
}

/// A comment removed from a line.
struct Cut {
    /// In the source line.
    range: Range<usize>,
    /// Where the comment was, in `Line::visible`.
    at: usize,
    /// Bytes removed up to and including this comment.
    removed: usize,
}

/// A line, or what follows the end of a multi-line comment on it, with its comments cut out.
/// vimwiki decides what a line is from what is then left.
pub(crate) struct Line<'l, 'a> {
    pub(crate) source: &'l Source<'l, 'a>,
    range: Range<usize>,
    visible: Cow<'l, str>,
    cuts: Vec<Cut>,
    /// How many of `cuts` have been sent to the sink.
    sent: Cell<usize>,
    /// Position in the source of a `%%+` that this line does not close.
    pub(crate) open_comment: Option<usize>,
    /// Bytes of indentation in `visible`.
    pub(crate) indent: usize,
    /// End of `visible` without trailing blanks.
    end: usize,
}

impl<'l, 'a> Line<'l, 'a> {
    /// The line from `start` on. Comments stay part of the text when `verbatim`.
    pub(crate) fn new(source: &'l Source<'l, 'a>, start: usize, verbatim: bool) -> Self {
        let bytes = source.text.as_bytes();
        let mut end = bytes.len();
        let mut cuts: Vec<Cut> = Vec::new();
        let mut open_comment = None;
        let mut visible = String::new();
        let mut from = start;
        while !verbatim && let Some(open) = find(bytes, from, end, COMMENT_OPEN) {
            let Some(close) = find(bytes, open + COMMENT_OPEN.len(), end, COMMENT_CLOSE) else {
                open_comment = Some(open);
                end = open;
                break;
            };
            visible.push_str(&source.text[from..open]);
            from = close + COMMENT_CLOSE.len();
            cuts.push(Cut {
                range: open..from,
                at: visible.len(),
                removed: from - start - visible.len(),
            });
        }
        let visible = if cuts.is_empty() {
            Cow::Borrowed(&source.text[start..end])
        } else {
            visible.push_str(&source.text[from..end]);
            Cow::Owned(visible)
        };
        let text = visible.trim_end_matches(is_blank);
        Line {
            source,
            range: start..end,
            indent: text.len() - text.trim_start_matches(is_blank).len(),
            end: text.len(),
            visible,
            cuts,
            sent: Cell::new(0),
            open_comment,
        }
    }

    /// The line without comments and surrounding blanks.
    pub(crate) fn text(&self) -> &str {
        &self.visible[self.indent..self.end]
    }

    /// `text()` with the blanks that follow it.
    pub(crate) fn trimmed_start(&self) -> &str {
        &self.visible[self.indent..]
    }

    pub(crate) fn has_comments(&self) -> bool {
        !self.cuts.is_empty()
    }

    /// Four or more `-` and nothing else.
    pub(crate) fn is_rule(&self) -> bool {
        self.visible.len() >= 4 && self.visible.bytes().all(|b| b == b'-')
    }

    pub(crate) fn column(&self) -> usize {
        self.visible[..self.indent]
            .bytes()
            .map(|b| if b == b'\t' { TAB_WIDTH } else { 1 })
            .sum()
    }

    /// Position in the source of the byte at `at` in `text()`. The end of the text maps to the end
    /// of the line, comments and blanks included.
    pub(crate) fn at(&self, at: usize) -> usize {
        let at = self.indent + at;
        if at >= self.end {
            return self.range.end;
        }
        match self.cuts.partition_point(|cut| cut.at <= at) {
            0 => self.range.start + at,
            n => self.range.start + at + self.cuts[n - 1].removed,
        }
    }

    /// Position in the source right after the byte before `at` in `text()`. The start of the text
    /// maps to the start of the line.
    fn after(&self, at: usize) -> usize {
        if at == 0 {
            self.range.start
        } else {
            self.at(at - 1) + 1
        }
    }

    /// Span of a range of `text()`.
    pub(crate) fn span(&self, range: Range<usize>) -> Span {
        if range.is_empty() {
            let at = if range.start == self.text().len() {
                self.after(range.start)
            } else {
                self.at(range.start)
            };
            return self.source.span(at..at);
        }
        self.source
            .span(self.at(range.start)..self.after(range.end))
    }

    /// Span of the line without surrounding blanks.
    pub(crate) fn whole(&self) -> Span {
        self.source.span(self.source.trim(self.range.clone()))
    }

    /// What the source has between two delimiters in `text()`, one ending at `left` and the other
    /// starting at `right`: comments included, surrounding blanks not. The ends of `text()` stand
    /// for the ends of the line.
    pub(crate) fn content(&self, left: usize, right: usize) -> Range<usize> {
        self.source.trim(self.after(left)..self.at(right))
    }

    /// `text()[range]`, borrowed from the input where no comment interrupts it.
    pub(crate) fn slice(&self, range: Range<usize>) -> Cow<'a, str> {
        if range.is_empty() {
            return Cow::Borrowed("");
        }
        let source = self.at(range.start)..self.after(range.end);
        if source.len() == range.len() {
            self.source.slice(source)
        } else {
            Cow::Owned(self.text()[range].to_string())
        }
    }

    /// The next comment not sent yet, if it starts before `position` in the source.
    pub(crate) fn next_comment(&self, position: usize) -> Option<Range<usize>> {
        let cut = self.cuts.get(self.sent.get())?;
        (cut.range.start < position).then(|| {
            self.sent.set(self.sent.get() + 1);
            cut.range.clone()
        })
    }

    /// Mark the comments before `position` as sent.
    pub(crate) fn skip_comments(&self, position: usize) {
        while self.next_comment(position).is_some() {}
    }
}
