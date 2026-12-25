//! The block-level state machine shared by all reader APIs.
//!
//! [`Blocks::next`] advances over a window of the input and returns one
//! [`Unit`]: usually a line, or a whole fenced block. What a line means never
//! depends on earlier paragraphs or lists, so units carry no nesting;
//! [`place_item`] tells the consumers how a list item changes the open lists.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::ast::{Align, Checkbox, Column, Diagnostic, Marker, Severity, Span};
use crate::text::Run;

const FIRST_HEADER: &[u8] = b"Content-Type: text/x-zim-wiki";
const WIKI_FORMAT: &str = "zim 0.6";
/// Fewer dashes than this are text.
const RULE_LENGTH: usize = 5;

#[derive(Debug)]
pub(crate) struct Unit<'a> {
    pub kind: UnitKind<'a>,
    /// From the start of the first line to the end of the last, without its
    /// terminator.
    pub span: Span,
}

#[derive(Debug)]
pub(crate) enum UnitKind<'a> {
    Header {
        name: String,
        value: Cow<'a, str>,
    },
    Blank,
    Heading {
        level: u8,
        content: Run<'a>,
    },
    Rule,
    Code {
        indent: usize,
        content: Cow<'a, str>,
    },
    Object {
        indent: usize,
        object_type: String,
        params: String,
        content: Cow<'a, str>,
    },
    /// Always followed by at least one `TableRow`.
    TableStart {
        columns: Vec<Column>,
        header: Vec<Cell<'a>>,
        header_span: Span,
    },
    TableRow {
        cells: Vec<Cell<'a>>,
    },
    Item {
        indent: usize,
        marker: Marker,
        content: Run<'a>,
    },
    /// One line of a paragraph.
    Line {
        indent: usize,
        content: Run<'a>,
    },
}

#[derive(Debug)]
pub(crate) struct Cell<'a> {
    pub content: Run<'a>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Fence {
    Code,
    Object,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    #[default]
    Start,
    Headers,
    Body,
}

#[derive(Debug, Default)]
pub(crate) struct Blocks {
    /// Input offset of the next unread byte.
    pos: usize,
    stage: Stage,
    /// Whether a body line was read. A rule must follow a newline, so the
    /// first line can't be one.
    body_started: bool,
    in_table: bool,
    /// How far the search for the closing line of the fence or for the end of
    /// the page header at `pos` got.
    /// Only set while waiting for more input.
    scanned: Option<usize>,
    /// Known blank lines after the first and the second line of a possible
    /// table at `pos`, as start and end.
    gaps: [(usize, usize); 2],
    /// The last closing line in the input per fence kind and indentation.
    /// Built when a search first fails, so that failing searches cost one
    /// pass over the input in total.
    last_closers: Option<HashMap<(Fence, usize), usize>>,
    pub diagnostics: Vec<Diagnostic>,
}

/// A line's content range and the start of the next line, as input offsets.
#[derive(Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
    next: usize,
}

/// Part of the input, starting at input offset `base`.
#[derive(Clone, Copy)]
pub(crate) struct Window<'a> {
    pub bytes: &'a [u8],
    pub base: usize,
    /// Whether the input ends where the window does. If not, the window must
    /// end with a complete line.
    pub is_last: bool,
}

impl<'a> Window<'a> {
    fn get(&self, start: usize, end: usize) -> &'a [u8] {
        &self.bytes[start - self.base..end - self.base]
    }

    fn line_at(&self, start: usize) -> Option<Line> {
        #[cfg(test)]
        LINES_READ.with(|count| count.set(count.get() + 1));
        let rest = &self.bytes[start - self.base..];
        if rest.is_empty() {
            return None;
        }
        let (mut len, next) = match rest.iter().position(|&b| b == b'\n') {
            Some(newline) => (newline, start + newline + 1),
            None => (rest.len(), start + rest.len()),
        };
        while len > 0 && rest[len - 1] == b'\r' {
            len -= 1;
        }
        Some(Line {
            start,
            end: start + len,
            next,
        })
    }

    fn text(&self, line: Line) -> &'a [u8] {
        self.get(line.start, line.end)
    }
}

#[cfg(test)]
thread_local! {
    /// Calls to [`Window::line_at`], to test that lines aren't read again and
    /// again.
    pub(crate) static LINES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Outcome of a step that may need to see further than the window reaches.
enum Look<T> {
    Found(T),
    Missing,
    NeedMore,
}

impl Blocks {
    /// The offset up to which the input has been read; bytes before it are
    /// not needed again.
    #[cfg(feature = "reader-batch")]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Reads the next unit. `None` means the window is exhausted, or, if it
    /// isn't the last one, that the next unit can't be determined yet.
    pub fn next<'a>(&mut self, window: Window<'a>) -> Option<Unit<'a>> {
        if self.stage == Stage::Start {
            window.line_at(self.pos)?;
            if window.bytes.starts_with("\u{feff}".as_bytes()) {
                self.pos += 3;
            }
            let rest = window.get(self.pos, window.base + window.bytes.len());
            self.stage = if rest.starts_with(FIRST_HEADER) {
                Stage::Headers
            } else {
                Stage::Body
            };
        }
        let mut line = window.line_at(self.pos)?;
        if self.stage == Stage::Headers {
            match self.header(window, line) {
                Look::Found(unit) => return Some(unit),
                Look::NeedMore => return None,
                Look::Missing => {
                    self.stage = Stage::Body;
                    if line.start == line.end {
                        self.pos = line.next;
                        line = window.line_at(self.pos)?;
                    }
                }
            }
        }
        self.body(window, line)
    }

    fn unit<'a>(&mut self, line: Line, kind: UnitKind<'a>) -> Option<Unit<'a>> {
        let start = self.pos;
        self.pos = line.next;
        self.body_started |= self.stage == Stage::Body;
        Some(Unit {
            kind,
            span: Span::new(start, line.end),
        })
    }

    fn header<'a>(&mut self, window: Window<'a>, line: Line) -> Look<Unit<'a>> {
        let text = window.text(line);
        let name_len = text
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            .count();
        if name_len == 0 || !matches!(text[name_len..], [b':'] | [b':', b' ' | b'\t', ..]) {
            return Look::Missing;
        }
        let first = text[name_len + 1..].trim_ascii();
        let mut end = self.scanned.take().unwrap_or(line.next);
        loop {
            let Some(next) = window.line_at(end) else {
                if window.is_last {
                    break;
                }
                self.scanned = Some(end);
                return Look::NeedMore;
            };
            let continuation = window.text(next);
            if !matches!(continuation.first(), Some(b' ' | b'\t')) || is_blank(continuation) {
                break;
            }
            end = next.next;
        }
        let mut value = Run::decode(first, 0).into_text();
        let mut last = line;
        while last.next < end
            && let Some(next) = window.line_at(last.next)
        {
            let value = value.to_mut();
            value.push('\n');
            value.push_str(&String::from_utf8_lossy(window.text(next).trim_ascii()));
            last = next;
        }
        let name = String::from_utf8_lossy(&text[..name_len]).into_owned();
        if name == "Wiki-Format" && value != WIKI_FORMAT {
            self.diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    format!("page is in format \"{value}\" but is read as \"{WIKI_FORMAT}\""),
                )
                .with_span(Span::new(line.start, last.end))
                .with_code("zimwiki::wiki-format"),
            );
        }
        self.unit(last, UnitKind::Header { name, value })
            .map_or(Look::Missing, Look::Found)
    }

    fn body<'a>(&mut self, window: Window<'a>, line: Line) -> Option<Unit<'a>> {
        let text = window.text(line);
        if self.in_table {
            if is_row(text) {
                let cells = split_row(text, line.start)
                    .map(|(bytes, base, span)| Cell {
                        content: Run::decode(bytes, base).unescape(),
                        span,
                    })
                    .collect();
                return self.unit(line, UnitKind::TableRow { cells });
            }
            self.in_table = false;
        }
        if is_blank(text) {
            return self.unit(line, UnitKind::Blank);
        }
        match text[0] {
            b'=' => {
                if let Some((level, content)) = heading(text, line.start) {
                    return self.unit(line, UnitKind::Heading { level, content });
                }
            }
            b'-' if self.body_started
                && text.len() >= RULE_LENGTH
                && text.iter().all(|&b| b == b'-') =>
            {
                return self.unit(line, UnitKind::Rule);
            }
            b'|' => match self.table_start(window, line) {
                Look::Found((last, kind)) => {
                    self.in_table = true;
                    return self.unit(last, kind);
                }
                Look::NeedMore => return None,
                Look::Missing => {}
            },
            _ => {}
        }

        let (indent, indent_len) = indentation(text);
        let rest = &text[indent_len..];
        let object = object_header(rest);
        let fence = if is_fence_line(rest, b"'''") {
            Some(Fence::Code)
        } else if object.is_some() {
            Some(Fence::Object)
        } else {
            None
        };
        if let Some(fence) = fence {
            match self.find_closer(window, line, fence, indent) {
                Look::Found(closer) => {
                    let body = window.get(line.next, closer.start);
                    let content = fenced_content(body, &text[..indent_len]);
                    let kind = match object {
                        Some((object_type, params)) => UnitKind::Object {
                            indent,
                            object_type,
                            params,
                            content,
                        },
                        None => UnitKind::Code { indent, content },
                    };
                    return self.unit(closer, kind);
                }
                Look::NeedMore => return None,
                Look::Missing => self.diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        "block has no closing line with the same indentation; read as text",
                    )
                    .with_span(Span::new(line.start, line.end))
                    .with_code("zimwiki::unclosed-block"),
                ),
            }
        }

        let content_start = line.start + indent_len;
        let kind = match bullet(rest) {
            Some((marker, len)) => UnitKind::Item {
                indent,
                marker,
                content: Run::decode(&rest[len..], content_start + len),
            },
            None => UnitKind::Line {
                indent,
                content: Run::decode(rest, content_start),
            },
        };
        self.unit(line, kind)
    }

    fn find_closer(
        &mut self,
        window: Window<'_>,
        opener: Line,
        fence: Fence,
        indent: usize,
    ) -> Look<Line> {
        if let Some(last) = &self.last_closers
            && last
                .get(&(fence, indent))
                .is_none_or(|&at| at <= opener.start)
        {
            return Look::Missing;
        }
        let mut at = self.scanned.take().unwrap_or(opener.next);
        while let Some(line) = window.line_at(at) {
            if closer(window.text(line)) == Some((fence, indent)) {
                return Look::Found(line);
            }
            at = line.next;
        }
        if !window.is_last {
            self.scanned = Some(at);
            return Look::NeedMore;
        }
        let mut last = HashMap::new();
        let mut at = opener.next;
        while let Some(line) = window.line_at(at) {
            if let Some(key) = closer(window.text(line)) {
                last.insert(key, line.start);
            }
            at = line.next;
        }
        self.last_closers = Some(last);
        Look::Missing
    }

    /// A table is a header row, an optional alignment row, and at least one more
    /// row; blank lines may separate these, but not the rows that follow.
    /// Returns the header and alignment rows as one line, up to the first body
    /// row.
    fn table_start<'a>(&mut self, window: Window<'a>, header: Line) -> Look<(Line, UnitKind<'a>)> {
        let text = window.text(header);
        if !is_row(text) {
            return Look::Missing;
        }
        let second = match self.row_after(window, header.next, 0) {
            Look::Found(line) => line,
            Look::Missing => return Look::Missing,
            Look::NeedMore => return Look::NeedMore,
        };
        let mut head = Line {
            next: second.start,
            ..header
        };
        let mut columns = Vec::new();
        if is_alignment_row(window.text(second)) {
            match self.row_after(window, second.next, 1) {
                Look::Found(body) => {
                    head = Line {
                        next: body.start,
                        ..second
                    };
                    columns = split_row(window.text(second), second.start)
                        .map(|(cell, _, _)| Column {
                            align: match (cell.starts_with(b":"), cell.ends_with(b":")) {
                                (true, true) => Align::Center,
                                (true, false) => Align::Left,
                                (false, true) => Align::Right,
                                (false, false) => Align::Normal,
                            },
                            wrap: false,
                        })
                        .collect();
                }
                Look::NeedMore => return Look::NeedMore,
                Look::Missing => {}
            }
        }
        let mut cells = Vec::new();
        for (i, (mut bytes, base, span)) in split_row(text, header.start).enumerate() {
            if columns.len() == i {
                columns.push(Column::default());
            }
            if bytes.ends_with(b"<") {
                columns[i].wrap = true;
                while let Some(rest) = bytes.strip_suffix(b"<") {
                    bytes = rest;
                }
                bytes = bytes.trim_ascii_end();
            }
            cells.push(Cell {
                content: Run::decode(bytes, base).unescape(),
                span,
            });
        }
        Look::Found((
            head,
            UnitKind::TableStart {
                columns,
                header: cells,
                header_span: Span::new(header.start, header.end),
            },
        ))
    }

    /// The row at `from` or after blank lines there. `gap` is the index of
    /// these blank lines in `gaps`.
    fn row_after(&mut self, window: Window<'_>, from: usize, gap: usize) -> Look<Line> {
        let (start, end) = self.gaps[gap];
        let mut at = if start == from { end } else { from };
        while let Some(line) = window.line_at(at) {
            let text = window.text(line);
            if is_row(text) {
                return Look::Found(line);
            }
            if !text.trim_ascii().is_empty() {
                return Look::Missing;
            }
            at = line.next;
        }
        self.gaps[gap] = (from, at);
        if window.is_last {
            Look::Missing
        } else {
            Look::NeedMore
        }
    }
}

/// What a list item at `indent` does to the open lists, given their
/// indentations and kinds from the outside in.
pub(crate) struct Placement {
    /// How many lists it ends.
    pub close: usize,
    /// Whether it starts a list, inside the last item of the innermost list
    /// that is still open.
    pub open: bool,
}

pub(crate) fn place_item(
    levels: impl DoubleEndedIterator<Item = (usize, bool)> + ExactSizeIterator,
    indent: usize,
    ordered: bool,
) -> Placement {
    let count = levels.len();
    let mut outward = levels.rev().peekable();
    let Some(&(innermost, _)) = outward.peek() else {
        return Placement {
            close: 0,
            open: true,
        };
    };
    if indent > innermost {
        return Placement {
            close: 0,
            open: true,
        };
    }
    let mut close = 0;
    while let Some((level, level_ordered)) = outward.next() {
        let fits = match outward.peek() {
            Some(&(parent, _)) => indent > parent,
            None => indent >= level,
        };
        if fits {
            let open = level_ordered != ordered;
            return Placement {
                close: close + usize::from(open),
                open,
            };
        }
        close += 1;
    }
    Placement {
        close: count,
        open: true,
    }
}

fn is_blank(text: &[u8]) -> bool {
    text.iter().all(|b| matches!(b, b' ' | b'\t'))
}

/// Indentation level and its length in bytes.
fn indentation(text: &[u8]) -> (usize, usize) {
    let (mut level, mut len) = (0, 0);
    loop {
        if text[len..].starts_with(b"\t") {
            len += 1;
        } else if text[len..].starts_with(b"    ") {
            len += 4;
        } else {
            return (level, len);
        }
        level += 1;
    }
}

fn heading(text: &[u8], base: usize) -> Option<(u8, Run<'_>)> {
    let marks = text.iter().take_while(|&&b| b == b'=').count();
    let after = &text[marks..];
    let content = after.trim_ascii_start();
    if marks < 2 || !matches!(after.first(), Some(b' ' | b'\t')) || content.is_empty() {
        return None;
    }
    let start = text.len() - content.len();
    let closing = content.iter().rev().take_while(|&&b| b == b'=').count();
    let mut end = content[..content.len() - closing].trim_ascii_end().len();
    if end == 0 {
        // Only `=` signs: the first is the title.
        end = 1;
    }
    let level = 7 - marks.min(6) as u8;
    Some((level, Run::decode(&content[..end], base + start)))
}

fn is_fence_line(text: &[u8], fence: &[u8]) -> bool {
    text.strip_prefix(fence)
        .is_some_and(|rest| rest.trim_ascii().is_empty())
}

fn closer(text: &[u8]) -> Option<(Fence, usize)> {
    let (indent, len) = indentation(text);
    let rest = &text[len..];
    if is_fence_line(rest, b"'''") {
        Some((Fence::Code, indent))
    } else if is_fence_line(rest, b"}}}") {
        Some((Fence::Object, indent))
    } else {
        None
    }
}

/// Type and parameters of a `{{{type: params` line.
fn object_header(text: &[u8]) -> Option<(String, String)> {
    let header = text.strip_prefix(b"{{{")?.trim_ascii();
    let colon = header.iter().position(|&b| b == b':')?;
    let object_type = &header[..colon];
    if object_type.is_empty() || object_type.iter().any(u8::is_ascii_whitespace) {
        return None;
    }
    Some((
        String::from_utf8_lossy(object_type).into_owned(),
        String::from_utf8_lossy(header[colon + 1..].trim_ascii()).into_owned(),
    ))
}

/// `body` with `indent` removed from the start of each line that has it, and
/// without the last line terminator unless there are only blank lines.
fn fenced_content<'a>(body: &'a [u8], indent: &[u8]) -> Cow<'a, str> {
    if indent.is_empty() && !body.contains(&b'\r') {
        return String::from_utf8_lossy(without_last_newline(body));
    }
    let mut content = Vec::with_capacity(body.len());
    for (i, mut line) in body.split(|&b| b == b'\n').enumerate() {
        if i > 0 {
            content.push(b'\n');
        }
        while let Some(rest) = line.strip_suffix(b"\r") {
            line = rest;
        }
        content.extend_from_slice(line.strip_prefix(indent).unwrap_or(line));
    }
    let content = without_last_newline(&content);
    Cow::Owned(String::from_utf8_lossy(content).into_owned())
}

fn without_last_newline(content: &[u8]) -> &[u8] {
    match content.strip_suffix(b"\n") {
        Some(rest) if content.iter().any(|&b| b != b'\n') => rest,
        _ => content,
    }
}

/// Whether `line` closes an unindented block, an object or verbatim text.
#[cfg(feature = "writer-streaming")]
pub(crate) fn closes_block(line: &str, is_object: bool) -> bool {
    let fence = if is_object {
        Fence::Object
    } else {
        Fence::Code
    };
    closer(line.as_bytes()) == Some((fence, 0))
}

/// The bullet at the start of `text` and its length, including the
/// whitespace that must follow it.
fn bullet(text: &[u8]) -> Option<(Marker, usize)> {
    let (marker, len) = match text {
        [b'*', ..] => (Marker::Bullet, 1),
        [0xe2, 0x80, 0xa2, ..] => (Marker::UnicodeBullet, 3),
        [b'[', state, b']', ..] => {
            let state = match state {
                b' ' => Checkbox::Unchecked,
                b'*' => Checkbox::Checked,
                b'x' => Checkbox::XChecked,
                b'>' => Checkbox::Migrated,
                b'<' => Checkbox::Transmigrated,
                _ => return None,
            };
            (Marker::Checkbox(state), 3)
        }
        [first, ..] if first.is_ascii_alphanumeric() => {
            let len = if first.is_ascii_digit() {
                text.iter().take_while(|b| b.is_ascii_digit()).count()
            } else {
                1
            };
            if text.get(len) != Some(&b'.') {
                return None;
            }
            let number = text[..len].iter().map(|&b| char::from(b)).collect();
            (Marker::Number(number), len + 1)
        }
        _ => return None,
    };
    let space = text[len..]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    (space > 0).then_some((marker, len + space))
}

fn is_row(text: &[u8]) -> bool {
    let text = text.trim_ascii_end();
    text.len() >= 2 && text.starts_with(b"|") && text.ends_with(b"|")
}

/// Whether a row can be the line that sets the column alignment.
fn is_alignment_row(text: &[u8]) -> bool {
    let text = text.trim_ascii_end();
    text.len() >= 3 && text.iter().all(|b| matches!(b, b'|' | b' ' | b'-' | b':'))
}

/// Splits a row at its unescaped pipes into trimmed, still escaped cells.
/// Like Zim, takes a run of pipes at either end of the row for one.
fn split_row(row: &[u8], base: usize) -> impl Iterator<Item = (&[u8], usize, Span)> {
    let row = row.trim_ascii_end();
    let mut end = row.len() - 1;
    let start = row[..end].iter().take_while(|&&b| b == b'|').count();
    while end > start && row[end - 1] == b'|' {
        let backslashes = row[..end - 1]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count();
        if backslashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    let mut next = Some(start);
    std::iter::from_fn(move || {
        let from = next?;
        let mut to = from;
        while to < end && row[to] != b'|' {
            to += if row[to] == b'\\' { 2 } else { 1 };
        }
        let to = to.min(end);
        next = (to < end).then_some(to + 1);
        let cell = &row[from..to];
        let content = cell.trim_ascii_start();
        let offset = base + to - content.len();
        let span = Span::new(base + from - 1, base + to);
        Some((content.trim_ascii_end(), offset, span))
    })
}
