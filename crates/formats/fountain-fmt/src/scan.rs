//! Lexical rules shared by the block parser, the inline parser and the writer.

use std::borrow::Cow;
use std::ops::Range;

pub(crate) fn is_ws(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}

/// `range` of `buf` without surrounding whitespace.
pub(crate) fn trim_range(buf: &str, range: Range<usize>) -> Range<usize> {
    let text = &buf[range.clone()];
    let start = range.start + (text.len() - text.trim_start_matches([' ', '\t']).len());
    start..start + trim(text).len()
}

pub(crate) fn is_ws_only(line: &[u8]) -> bool {
    line.iter().all(|&b| is_ws(b))
}

/// Whether a whitespace-only line has the two spaces that keep the dialogue or
/// note around it together.
pub(crate) fn is_connecting(line: &[u8]) -> bool {
    line.iter().filter(|&&b| b == b' ').count() >= 2
}

/// Length of the line ending at `pos`, 0 if there is none. `None` if a `\r` ends
/// the buffer, so that a `\n` may still follow.
pub(crate) fn newline_len(buf: &[u8], pos: usize, eof: bool) -> Option<usize> {
    match buf[pos] {
        b'\n' => Some(1),
        b'\r' => match buf.get(pos + 1) {
            Some(b'\n') => Some(2),
            None if !eof => None,
            _ => Some(1),
        },
        _ => Some(0),
    }
}

enum NoteEnd {
    /// Offset just past the `]]`.
    Closed(usize),
    /// No `]]` before the empty line, or end of input, at this offset.
    Unclosed(usize),
    More,
}

/// Resumable search for the `]]` of a note. Fountain doesn't look for closing
/// syntax past an empty line.
struct NoteScan {
    open: usize,
    pos: usize,
    line: usize,
}

impl NoteScan {
    fn new(open: usize) -> Self {
        NoteScan {
            open,
            pos: open + 2,
            line: open,
        }
    }

    fn run(&mut self, buf: &[u8], eof: bool) -> NoteEnd {
        loop {
            let Some(&b) = buf.get(self.pos) else {
                return if eof {
                    NoteEnd::Unclosed(buf.len())
                } else {
                    NoteEnd::More
                };
            };
            match b {
                b']' => match buf.get(self.pos + 1) {
                    Some(b']') => return NoteEnd::Closed(self.pos + 2),
                    None if !eof => return NoteEnd::More,
                    _ => self.pos += 1,
                },
                b'\n' | b'\r' => {
                    let Some(len) = newline_len(buf, self.pos, eof) else {
                        return NoteEnd::More;
                    };
                    let line = &buf[self.line..self.pos];
                    if is_ws_only(line) && !is_connecting(line) {
                        return NoteEnd::Unclosed(self.pos);
                    }
                    self.pos += len;
                    self.line = self.pos;
                }
                _ => self.pos += 1,
            }
        }
    }
}

/// Offset just past the `*/` that closes a boneyard whose text starts at `from`.
fn boneyard_end(buf: &[u8], from: usize) -> Option<usize> {
    buf[from..]
        .windows(2)
        .position(|w| w == b"*/")
        .map(|i| from + i + 2)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MarkKind {
    /// A backslash and the character it escapes.
    Escape,
    Note,
    Boneyard,
}

/// A place in a line where characters don't have their usual meaning.
#[derive(Clone, Debug)]
pub(crate) struct Mark {
    pub(crate) kind: MarkKind,
    /// Includes the delimiters.
    pub(crate) range: Range<usize>,
}

/// A line without its line ending. A line break inside a boneyard or note
/// doesn't end the line.
#[derive(Debug, Default)]
pub(crate) struct Line {
    pub(crate) range: Range<usize>,
    /// In order, without overlap.
    pub(crate) marks: Vec<Mark>,
}

enum Mode {
    Text,
    Boneyard { open: usize },
    Note(NoteScan),
}

/// The tokenizer: splits input into lines and finds their escapes, notes and
/// boneyards, which every later stage takes from [`Line::marks`]. Resumable:
/// `next_line` continues where it ran out of input.
pub(crate) struct LineScan {
    pos: usize,
    line_start: usize,
    /// Marks found so far in the current line.
    marks: Vec<Mark>,
    mode: Mode,
    /// No `[[` before this offset can be closed.
    notes_unclosed_until: usize,
    /// No `*/` follows.
    boneyards_unclosed: bool,
    /// Offsets of openers without a closer.
    pub(crate) unclosed: Vec<(usize, &'static str)>,
}

impl LineScan {
    pub(crate) fn new(start: usize) -> Self {
        LineScan {
            pos: start,
            line_start: start,
            marks: Vec::new(),
            mode: Mode::Text,
            notes_unclosed_until: 0,
            boneyards_unclosed: false,
            unclosed: Vec::new(),
        }
    }

    pub(crate) fn line_start(&self) -> usize {
        self.line_start
    }

    /// Account for `n` bytes having been removed from the front of the buffer.
    pub(crate) fn rebase(&mut self, n: usize) {
        self.pos -= n;
        self.line_start -= n;
        for mark in &mut self.marks {
            shift(&mut mark.range, n);
        }
        self.notes_unclosed_until = self.notes_unclosed_until.saturating_sub(n);
        match &mut self.mode {
            Mode::Text => {}
            Mode::Boneyard { open } => *open -= n,
            Mode::Note(note) => {
                note.open -= n;
                note.pos -= n;
                note.line -= n;
            }
        }
    }

    fn mark(&mut self, kind: MarkKind, range: Range<usize>) {
        self.pos = range.end;
        self.marks.push(Mark { kind, range });
    }

    fn take_line(&mut self, range: Range<usize>) -> Option<Line> {
        let marks = std::mem::take(&mut self.marks);
        Some(Line { range, marks })
    }

    /// The next line, or `None` if input ran out.
    pub(crate) fn next_line(&mut self, buf: &[u8], eof: bool) -> Option<Line> {
        loop {
            match &mut self.mode {
                Mode::Boneyard { open } => {
                    let open = *open;
                    if let Some(end) = boneyard_end(buf, self.pos) {
                        self.mark(MarkKind::Boneyard, open..end);
                        self.mode = Mode::Text;
                    } else if eof {
                        self.boneyards_unclosed = true;
                        self.unclosed.push((open, "/*"));
                        self.pos = open + 1;
                        self.mode = Mode::Text;
                    } else {
                        // The last byte may be the `*` of a split `*/`.
                        self.pos = self.pos.max(buf.len().saturating_sub(1));
                        return None;
                    }
                }
                Mode::Note(note) => match note.run(buf, eof) {
                    NoteEnd::Closed(end) => {
                        let open = note.open;
                        self.mark(MarkKind::Note, open..end);
                        self.mode = Mode::Text;
                    }
                    NoteEnd::Unclosed(until) => {
                        self.unclosed.push((note.open, "[["));
                        self.pos = note.open + 1;
                        self.notes_unclosed_until = until;
                        self.mode = Mode::Text;
                    }
                    NoteEnd::More => return None,
                },
                Mode::Text => {
                    let Some(&b) = buf.get(self.pos) else {
                        if !eof || self.line_start == buf.len() {
                            return None;
                        }
                        let line = self.line_start..buf.len();
                        self.line_start = buf.len();
                        return self.take_line(line);
                    };
                    if !matches!(b, b'\\' | b'\n' | b'\r' | b'/' | b'[') {
                        self.pos += 1;
                        continue;
                    }
                    let next = buf.get(self.pos + 1).copied();
                    if next.is_none() && !eof && b != b'\n' {
                        return None;
                    }
                    match (b, next) {
                        (b'\n' | b'\r', _) => {
                            let line = self.line_start..self.pos;
                            self.pos += newline_len(buf, self.pos, eof)?;
                            self.line_start = self.pos;
                            return self.take_line(line);
                        }
                        (b'\\', Some(c)) if c.is_ascii_punctuation() => {
                            self.mark(MarkKind::Escape, self.pos..self.pos + 2);
                        }
                        (b'/', Some(b'*')) if !self.boneyards_unclosed => {
                            self.mode = Mode::Boneyard { open: self.pos };
                            self.pos += 2;
                        }
                        (b'[', Some(b'[')) if self.pos >= self.notes_unclosed_until => {
                            self.mode = Mode::Note(NoteScan::new(self.pos));
                        }
                        _ => self.pos += 1,
                    }
                }
            }
        }
    }
}

/// What the start (and for some elements the end) of a line says about it,
/// regardless of the lines around it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Marker {
    /// No marker. Its meaning depends on the surrounding lines.
    Plain,
    BoneyardOnly,
    NoteOnly,
    Scene,
    Action,
    Character,
    Transition,
    Centered,
    Lyric,
    Section,
    Synopsis,
    PageBreak,
}

impl Marker {
    /// Elements that are left out of the formatted screenplay, or end the page,
    /// separate their neighbors the way an empty line does.
    pub(crate) fn separates(self) -> bool {
        matches!(
            self,
            Marker::BoneyardOnly
                | Marker::NoteOnly
                | Marker::Section
                | Marker::Synopsis
                | Marker::PageBreak
        )
    }
}

/// Offsets are into the same buffer as the [`Line`]'s.
pub(crate) struct Shape {
    pub(crate) marker: Marker,
    /// Start of the element, after whitespace and leading boneyards.
    pub(crate) start: usize,
    /// End of the element, before trailing whitespace.
    pub(crate) end: usize,
    /// Number of boneyards before `start`. They are the line's first marks.
    pub(crate) boneyards: usize,
}

/// An element whose text may end with a closer (`#1#`, `^` or `<`), which only
/// notes and boneyards may follow.
pub(crate) struct Closed {
    pub(crate) content: Range<usize>,
    /// The closer, or empty if there is none.
    pub(crate) closer: Range<usize>,
    /// What follows the closer.
    pub(crate) trailing: Range<usize>,
}

impl Line {
    /// The first line of `text`.
    pub(crate) fn of(text: &str) -> Line {
        LineScan::new(0)
            .next_line(text.as_bytes(), true)
            .unwrap_or_default()
    }

    /// Classify a line that isn't whitespace-only.
    pub(crate) fn shape(&self, buf: &str) -> Shape {
        let bytes = buf.as_bytes();
        let end = trim_range(buf, self.range.clone()).end;
        let mut start = self.range.start;
        let mut boneyards = 0;
        loop {
            while start < end && is_ws(bytes[start]) {
                start += 1;
            }
            match self.marks.get(boneyards) {
                Some(mark) if mark.kind == MarkKind::Boneyard && mark.range.start == start => {
                    start = mark.range.end;
                    boneyards += 1;
                }
                _ => break,
            }
        }
        Shape {
            marker: self.marker(buf, start..end, self.marks.get(boneyards)),
            start,
            end,
            boneyards,
        }
    }

    /// `next` is the first mark that isn't before `range`.
    fn marker(&self, buf: &str, range: Range<usize>, next: Option<&Mark>) -> Marker {
        let text = &buf[range.clone()];
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return Marker::BoneyardOnly;
        };
        match first {
            '#' => Marker::Section,
            '=' if text.len() >= 3 && text.bytes().all(|b| b == b'=') => Marker::PageBreak,
            '=' => Marker::Synopsis,
            '~' => Marker::Lyric,
            '!' => Marker::Action,
            '>' if !self.centered(buf, range.clone()).closer.is_empty() => Marker::Centered,
            '>' => Marker::Transition,
            '.' if can_force_scene(chars.as_str()) => Marker::Scene,
            '@' if !self
                .character(buf, range.start + 1..range.end)
                .content
                .is_empty() =>
            {
                Marker::Character
            }
            '[' if next.is_some_and(|mark| mark.kind == MarkKind::Note && mark.range == range) => {
                Marker::NoteOnly
            }
            _ => Marker::Plain,
        }
    }

    /// Whether the text up to `end` ends with an unescaped `ch`.
    pub(crate) fn ends_with(&self, buf: &str, end: usize, ch: char) -> bool {
        buf[self.range.start..end].ends_with(ch)
            && !self
                .marks
                .iter()
                .any(|mark| mark.kind == MarkKind::Escape && mark.range.end == end)
    }

    /// The end of `range` without the notes, boneyards and whitespace there.
    fn end_before_notes(&self, buf: &str, range: &Range<usize>) -> usize {
        let trimmed_end = |end: usize| trim_range(buf, range.start..end).end;
        let mut end = trimmed_end(range.end);
        for mark in self.marks.iter().rev() {
            if mark.range.end > end {
                continue;
            }
            if mark.kind == MarkKind::Escape
                || mark.range.end < end
                || mark.range.start < range.start
            {
                break;
            }
            end = trimmed_end(mark.range.start);
        }
        end
    }

    fn unclosed(buf: &str, range: Range<usize>) -> Closed {
        Closed {
            content: trim_range(buf, range.clone()),
            closer: range.end..range.end,
            trailing: range.end..range.end,
        }
    }

    /// Split a line that starts with `>`.
    pub(crate) fn centered(&self, buf: &str, range: Range<usize>) -> Closed {
        let range = range.start + 1..range.end;
        let end = self.end_before_notes(buf, &range);
        if end == range.start || !self.ends_with(buf, end, '<') {
            return Self::unclosed(buf, range);
        }
        Closed {
            content: trim_range(buf, range.start..end - 1),
            closer: end - 1..end,
            trailing: end..range.end,
        }
    }

    /// Split a character cue. The closer is the `^` of dual dialogue.
    pub(crate) fn character(&self, buf: &str, range: Range<usize>) -> Closed {
        let end = self.end_before_notes(buf, &range);
        if end == range.start || !self.ends_with(buf, end, '^') {
            return Self::unclosed(buf, range);
        }
        Closed {
            content: trim_range(buf, range.start..end - 1),
            closer: end - 1..end,
            trailing: end..range.end,
        }
    }

    /// Split a scene heading. The closer is the scene number, with its `#`s.
    pub(crate) fn scene(&self, buf: &str, range: Range<usize>) -> Closed {
        let end = self.end_before_notes(buf, &range);
        if end == range.start || !self.ends_with(buf, end, '#') {
            return Self::unclosed(buf, range);
        }
        let inner = &buf[range.start..end - 1];
        let Some(open) = inner.rfind('#') else {
            return Self::unclosed(buf, range);
        };
        let number = &inner[open + 1..];
        let open = range.start + open;
        let valid = !number.is_empty()
            && number
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '.');
        if !valid || !self.ends_with(buf, open + 1, '#') {
            return Self::unclosed(buf, range);
        }
        Closed {
            content: trim_range(buf, range.start..open),
            closer: open..end,
            trailing: end..range.end,
        }
    }

    /// The text from `start` to the end of the line, without notes and
    /// boneyards.
    fn visible<'b>(&self, buf: &'b str, start: usize) -> Cow<'b, str> {
        let mut text = Cow::Borrowed("");
        let mut from = start;
        for mark in &self.marks {
            if mark.kind == MarkKind::Escape || mark.range.start < start {
                continue;
            }
            text += &buf[from..mark.range.start];
            from = mark.range.end;
        }
        text += &buf[from..self.range.end];
        text
    }

    /// Whether the line from `start` reads as an unforced transition when set
    /// off by empty lines. Whitespace at the end counts, since that is how a
    /// writer opts out, but whitespace before a note there doesn't.
    pub(crate) fn is_transition(&self, buf: &str, start: usize) -> bool {
        let text = self.visible(buf, start);
        let before_note = self
            .marks
            .last()
            .is_some_and(|mark| mark.kind != MarkKind::Escape && mark.range.end == self.range.end);
        let text = if before_note {
            text.trim_end_matches([' ', '\t'])
        } else {
            &*text
        };
        text.ends_with("TO:") && !text.chars().any(char::is_lowercase)
    }

    /// Whether the line from `start` reads as an unforced character cue when an
    /// empty line precedes it and dialogue follows. Only the parenthesized
    /// extensions may contain lowercase letters.
    pub(crate) fn is_character(&self, buf: &str, start: usize) -> bool {
        let mut in_extension = false;
        let mut has_letter = false;
        for c in self.visible(buf, start).chars() {
            match c {
                '(' => in_extension = true,
                ')' => in_extension = false,
                _ if !in_extension && c.is_alphabetic() => {
                    if !c.is_uppercase() {
                        return false;
                    }
                    has_letter = true;
                }
                _ => {}
            }
        }
        has_letter && !in_extension
    }
}

/// Whether a `.` before `text` makes it a scene heading. It doesn't before
/// punctuation, so that an action can start with an ellipsis.
pub(crate) fn can_force_scene(text: &str) -> bool {
    text.starts_with(char::is_alphanumeric)
}

pub(crate) fn scene_prefix(text: &str) -> Option<&'static str> {
    // Longest first: `INT./EXT` also starts with `INT.`.
    const PREFIXES: [(&str, &str); 6] = [
        ("INT./EXT", "INT/EXT"),
        ("INT/EXT", "INT/EXT"),
        ("I/E", "I/E"),
        ("INT", "INT"),
        ("EXT", "EXT"),
        ("EST", "EST"),
    ];
    let bytes = text.as_bytes();
    PREFIXES.iter().find_map(|(prefix, name)| {
        let n = prefix.len();
        (bytes.len() > n
            && bytes[..n].eq_ignore_ascii_case(prefix.as_bytes())
            && matches!(bytes[n], b'.' | b' '))
        .then_some(*name)
    })
}

/// For a `key: value` line, the end of the key and the start of the value.
pub(crate) fn title_key(line: &str) -> Option<(usize, usize)> {
    if !line.starts_with(char::is_alphanumeric) {
        return None;
    }
    let colon = line.find(':')?;
    Some((line[..colon].trim_end_matches([' ', '\t']).len(), colon + 1))
}

/// Whether `line` has one of the keys that identify a title page. Any key is
/// allowed on one, but `FADE IN:` alone must not start one.
pub(crate) fn is_title_line(line: &str) -> bool {
    const KEYS: [&str; 9] = [
        "title",
        "credit",
        "author",
        "authors",
        "source",
        "draft date",
        "contact",
        "copyright",
        "notes",
    ];
    title_key(line)
        .is_some_and(|(end, _)| KEYS.iter().any(|key| line[..end].eq_ignore_ascii_case(key)))
}

/// Whether `line` continues the value of the title page field above it.
pub(crate) fn is_title_continuation(line: &str) -> bool {
    (line.starts_with("   ") || line.trim_start_matches(' ').starts_with('\t'))
        && !is_ws_only(line.as_bytes())
}

pub(crate) enum TitleStart {
    Yes,
    No,
    /// The lines could be fields, but none has a recognized key yet.
    Undecided,
}

/// Whether `lines` would be read as a title page. `first` if they start the
/// document rather than follow undecided lines.
pub(crate) fn title_start(lines: &str, mut first: bool) -> TitleStart {
    let lines = lines
        .split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'));
    for line in lines {
        if is_title_line(line) {
            return TitleStart::Yes;
        }
        if title_key(line).is_none() && (first || !is_title_continuation(line)) {
            return TitleStart::No;
        }
        first = false;
    }
    TitleStart::Undecided
}

/// Move `range` along with the `n` bytes removed from the front of its buffer.
pub(crate) fn shift(range: &mut Range<usize>, n: usize) {
    range.start -= n;
    range.end -= n;
}
