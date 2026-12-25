//! Spelling emphasis so that a parser finds the spans that were meant.
//!
//! Delimiters next to each other merge into one run, and whether a run can open
//! or close a span depends on the characters around it. A letter there can be
//! written as an entity, which counts as punctuation, so there is a choice. This
//! tries the most readable spelling first, and checks each one with the matching
//! rules of the spec's section on emphasis.

use crate::writer::push_entity;

/// The delimiters written in a leaf, in order.
#[derive(Default)]
pub(crate) struct Delimiters {
    marks: Vec<Mark>,
    /// The spans that are open, by number.
    open: Vec<usize>,
    spans: usize,
}

#[derive(Clone, Copy)]
enum Mark {
    Delimiter(Delimiter),
    /// Delimiters inside a link or image don't match any outside.
    StartLink,
    EndLink,
}

#[derive(Clone, Copy)]
struct Delimiter {
    /// Where it is in the text.
    at: usize,
    len: usize,
    byte: u8,
    opens: bool,
    span: usize,
}

impl Delimiters {
    pub fn clear(&mut self) {
        self.marks.clear();
        self.open.clear();
    }

    pub fn open(&mut self, at: usize, delimiter: &str) {
        self.spans += 1;
        self.open.push(self.spans);
        self.push(at, delimiter, true, self.spans);
    }

    pub fn close(&mut self, at: usize, delimiter: &str) {
        let span = self.open.pop().unwrap_or_default();
        self.push(at, delimiter, false, span);
    }

    fn push(&mut self, at: usize, delimiter: &str, opens: bool, span: usize) {
        self.marks.push(Mark::Delimiter(Delimiter {
            at,
            len: delimiter.len(),
            byte: delimiter.as_bytes()[0],
            opens,
            span,
        }));
    }

    pub fn start_link(&mut self) {
        self.marks.push(Mark::StartLink);
    }

    pub fn end_link(&mut self) {
        self.marks.push(Mark::EndLink);
    }

    /// Forget the innermost open link and what is in it, which won't change
    /// anymore.
    pub fn drop_link(&mut self) {
        self.marks.truncate(self.last_link());
    }

    fn last_link(&self) -> usize {
        let mut depth = 0;
        let start = self.marks.iter().rposition(|mark| {
            match mark {
                Mark::EndLink => depth += 1,
                Mark::StartLink if depth == 0 => return true,
                Mark::StartLink => depth -= 1,
                Mark::Delimiter(_) => {}
            }
            false
        });
        start.unwrap_or(self.marks.len())
    }

    /// The final spelling of `text[from..]`, if it isn't what `text` has.
    pub fn settle(&self, text: &str, from: usize) -> Option<String> {
        settle(&self.marks, text, from)
    }

    /// The same for the text of the innermost open link, which starts at `from`.
    pub fn settle_link(&self, text: &str, from: usize) -> Option<String> {
        settle(self.marks.get(self.last_link() + 1..)?, text, from)
    }
}

/// How far to depart from the most readable spelling.
#[derive(Clone, Copy, PartialEq)]
enum Spelling {
    /// Entities only where a run could not open or close otherwise.
    Plain,
    /// Entities so that, where possible, runs that open can't also close, and
    /// the other way around.
    OneWay,
    /// The same, with `_` for `*` or the other way around for spans that touch
    /// or are directly inside one with the same marker. Input that needs this
    /// doesn't exist, only trees built by other means.
    OtherMarkers,
}

fn settle(marks: &[Mark], text: &str, from: usize) -> Option<String> {
    if !marks.iter().any(|m| matches!(m, Mark::Delimiter(_))) {
        return None;
    }
    for spelling in [Spelling::Plain, Spelling::OneWay] {
        let mut layout = Layout::new(marks, text, from);
        layout.encode(spelling);
        if layout.is_read_as_meant(marks) {
            return layout.write(marks, marks, text, from);
        }
    }
    // If this one fails too, no spelling is known.
    let switched = other_markers(marks);
    let mut layout = Layout::new(&switched, text, from);
    layout.encode(Spelling::OtherMarkers);
    layout.write(marks, &switched, text, from)
}

fn other_markers(marks: &[Mark]) -> Vec<Mark> {
    let mut marks = marks.to_vec();
    // The markers of the open spans, and 0 for a link.
    let mut open = Vec::new();
    // The end and marker of the last closing delimiter.
    let mut closed = (usize::MAX, 0);
    for mark in &mut marks {
        match mark {
            Mark::StartLink => open.push(0),
            Mark::EndLink => {
                open.pop();
            }
            Mark::Delimiter(d) if d.opens => {
                let taken = if closed.0 == d.at {
                    closed.1
                } else {
                    open.last().copied().unwrap_or(0)
                };
                if d.byte == taken {
                    d.byte = match d.byte {
                        b'*' => b'_',
                        b'_' => b'*',
                        other => other,
                    };
                }
                open.push(d.byte);
            }
            Mark::Delimiter(d) => {
                d.byte = open.pop().unwrap_or(d.byte);
                closed = (d.at + d.len, d.byte);
            }
        }
    }
    marks
}

// ── Runs ─────────────────────────────────────────────────────────────────────

/// A character next to a run.
struct Neighbor {
    at: usize,
    /// `None` at the edge of the text.
    char: Option<char>,
    encoded: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Space,
    Word,
    Punctuation,
}

impl Neighbor {
    /// Parsers disagree on what is punctuation outside ASCII, and
    /// `unsure_is_word` says how to take such a character.
    fn class(&self, unsure_is_word: bool) -> Class {
        match self.char {
            None => Class::Space,
            Some(c) if c.is_whitespace() => Class::Space,
            Some(_) if self.encoded => Class::Punctuation,
            Some(c) if c.is_alphanumeric() || (unsure_is_word && may_be_word(c)) => Class::Word,
            Some(_) => Class::Punctuation,
        }
    }

    fn may_be_word(&self) -> bool {
        self.class(true) == Class::Word
    }

    fn may_be_punctuation(&self) -> bool {
        self.class(false) == Class::Punctuation
    }
}

/// Whether a parser might not count `c`, which is not whitespace, as
/// punctuation. The standard library can't tell for characters outside ASCII, so
/// only the ones common in prose are listed.
fn may_be_word(c: char) -> bool {
    !(c.is_ascii_punctuation()
        || matches!(c, '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{2043}')
        || matches!(c, '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}')
        || matches!(c, '«' | '»' | '¡' | '¿' | '§' | '¶' | '·'))
}

/// Delimiters next to each other with the same marker.
struct Run {
    byte: u8,
    at: usize,
    len: usize,
    /// The first of its delimiters in the marks, and the one after its last.
    /// The closing ones come first.
    first: usize,
    end: usize,
    opens: bool,
    closes: bool,
    /// The neighbors before and after it, by index.
    before: usize,
    after: usize,
}

impl Run {
    /// `_` and `~` neither open nor close inside a word.
    fn is_never_in_word(&self) -> bool {
        self.byte == b'_' || (self.byte == b'~' && self.len == 1)
    }
}

enum Item {
    Run(Run),
    StartLink,
    EndLink,
}

struct Layout {
    items: Vec<Item>,
    /// In order, with one entry for a character that is between two runs.
    neighbors: Vec<Neighbor>,
    /// A span has nothing in it, so its delimiters are one run.
    has_empty_span: bool,
}

impl Layout {
    fn new(marks: &[Mark], text: &str, from: usize) -> Layout {
        let mut items: Vec<Item> = Vec::new();
        let mut has_empty_span = false;
        for (i, mark) in marks.iter().enumerate() {
            let d = match mark {
                Mark::StartLink => {
                    items.push(Item::StartLink);
                    continue;
                }
                Mark::EndLink => {
                    items.push(Item::EndLink);
                    continue;
                }
                Mark::Delimiter(d) => d,
            };
            if let Some(Item::Run(run)) = items.last_mut()
                && run.byte == d.byte
                && run.at + run.len == d.at
            {
                has_empty_span |= run.opens && !d.opens;
                run.len += d.len;
                run.end = i + 1;
                run.opens |= d.opens;
                run.closes |= !d.opens;
            } else {
                items.push(Item::Run(Run {
                    byte: d.byte,
                    at: d.at,
                    len: d.len,
                    first: i,
                    end: i + 1,
                    opens: d.opens,
                    closes: !d.opens,
                    before: 0,
                    after: 0,
                }));
            }
        }

        let mut neighbors: Vec<Neighbor> = Vec::new();
        for item in &mut items {
            let Item::Run(run) = item else {
                continue;
            };
            // What is before `from` can't be written differently, but is never a
            // letter.
            let before = text[..run.at].char_indices().next_back();
            let (at, char) = before.map_or((from, None), |(at, c)| (at, Some(c)));
            if neighbors.last().is_none_or(|n| n.at != at) {
                neighbors.push(Neighbor {
                    at,
                    char,
                    encoded: false,
                });
            }
            run.before = neighbors.len() - 1;
            let at = run.at + run.len;
            neighbors.push(Neighbor {
                at,
                char: text[at..].chars().next(),
                encoded: false,
            });
            run.after = neighbors.len() - 1;
        }
        Layout {
            items,
            neighbors,
            has_empty_span,
        }
    }

    /// Choose the letters to write as entities.
    fn encode(&mut self, spelling: Spelling) {
        let neighbors = &mut self.neighbors;
        let encode = |neighbors: &mut Vec<Neighbor>, at: usize| {
            if neighbors[at].may_be_word() {
                neighbors[at].encoded = true;
            }
        };
        for item in &self.items {
            if let Item::Run(run) = item {
                let one_way = spelling != Spelling::Plain && run.opens != run.closes;
                if run.is_never_in_word() || one_way {
                    if run.opens {
                        encode(neighbors, run.before);
                    }
                    if run.closes {
                        encode(neighbors, run.after);
                    }
                }
            }
        }
        // `a*(` doesn't open and `)*a` doesn't close. An entity on one side of a
        // run can call for one on the other side, and so for the next run.
        let mut settle = |item: &Item| {
            if let Item::Run(run) = item {
                if run.opens && neighbors[run.after].may_be_punctuation() {
                    encode(neighbors, run.before);
                }
                if run.closes && neighbors[run.before].may_be_punctuation() {
                    encode(neighbors, run.after);
                }
            }
        };
        self.items.iter().for_each(&mut settle);
        self.items.iter().rev().for_each(&mut settle);
    }

    /// Write `text[from..]` with the chosen entities, and with the markers of
    /// `new` for those of `old`.
    fn write(&self, old: &[Mark], new: &[Mark], text: &str, from: usize) -> Option<String> {
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for neighbor in self.neighbors.iter().filter(|n| n.encoded) {
            if let Some(c) = neighbor.char {
                let mut entity = String::new();
                push_entity(&mut entity, c);
                edits.push((neighbor.at, c.len_utf8(), entity));
            }
        }
        for pair in old.iter().zip(new) {
            if let (Mark::Delimiter(old), Mark::Delimiter(new)) = pair
                && old.byte != new.byte
            {
                let marker = char::from(new.byte).to_string();
                edits.push((old.at, old.len, marker.repeat(old.len)));
            }
        }
        if edits.is_empty() {
            return None;
        }
        edits.sort_unstable_by_key(|edit| edit.0);
        let mut out = String::with_capacity(text.len() - from + 8 * edits.len());
        let mut done = from;
        for (at, len, replacement) in edits {
            out.push_str(&text[done..at]);
            out.push_str(&replacement);
            done = at + len;
        }
        out.push_str(&text[done..]);
        Some(out)
    }

    // ── Matching ─────────────────────────────────────────────────────────────

    /// Whether a parser gets the spans that the marks stand for.
    fn is_read_as_meant(&self, marks: &[Mark]) -> bool {
        let is_sure = |n: &Neighbor| n.class(true) == n.class(false);
        !self.has_empty_span
            && self.matches(marks, true)
            && (self.neighbors.iter().all(is_sure) || self.matches(marks, false))
    }

    fn matches(&self, marks: &[Mark], unsure_is_word: bool) -> bool {
        let delimiter = |at: usize| match marks[at] {
            Mark::Delimiter(d) => Some(d),
            _ => None,
        };
        let mut openers: Vec<Opener> = Vec::new();
        let mut links = vec![Link::default()];
        for item in &self.items {
            let run = match item {
                Item::Run(run) => run,
                Item::StartLink => {
                    links.push(Link {
                        base: openers.len(),
                        ..Link::default()
                    });
                    continue;
                }
                Item::EndLink => {
                    if links.pop().is_some_and(|link| link.base != openers.len()) {
                        return false;
                    }
                    continue;
                }
            };
            let Some(link) = links.last_mut() else {
                return false;
            };
            let before = self.neighbors[run.before].class(unsure_is_word);
            let after = self.neighbors[run.after].class(unsure_is_word);
            let can_open = after != Class::Space
                && (before != Class::Word || (after == Class::Word && !run.is_never_in_word()));
            let can_close = before != Class::Space
                && (after != Class::Word || (before == Class::Word && !run.is_never_in_word()));
            if (run.opens && !can_open)
                || (run.closes && !can_close)
                || (run.byte == b'~' && run.len > 2)
            {
                return false;
            }
            let both = can_open && can_close;

            let mut left = run.len;
            for closer in (run.first..run.end).filter_map(delimiter) {
                if closer.opens {
                    break;
                }
                // Everything opened after the right one is closed by now, so the
                // parser has to find that one first.
                if openers.len() <= link.base {
                    return false;
                }
                let Some(opener) = openers.last_mut() else {
                    return false;
                };
                if opener.byte != run.byte
                    || !((!both && !opener.both) || may_match(run.byte, run.len, opener.len))
                {
                    return false;
                }
                let taken = if left > 1 && opener.left > 1 { 2 } else { 1 };
                let meant = delimiter(opener.end - 1);
                if closer.len != taken
                    || meant.is_none_or(|d| d.span != closer.span || d.len != taken)
                {
                    return false;
                }
                left -= taken;
                opener.left -= taken;
                opener.end -= 1;
                if opener.left == 0 {
                    link.openers[kind(run.byte, opener.len)] -= 1;
                    openers.pop();
                }
            }

            if run.opens {
                // It must not close what is still open.
                let closes = |len: usize| {
                    link.openers[kind(run.byte, len)] > 0 && may_match(run.byte, run.len, len)
                };
                if can_close && (1..=3).any(closes) {
                    return false;
                }
                link.openers[kind(run.byte, run.len)] += 1;
                openers.push(Opener {
                    byte: run.byte,
                    len: run.len,
                    left,
                    both,
                    end: run.end,
                });
            }
        }
        openers.is_empty()
    }
}

/// A run that has opened spans not closed yet.
struct Opener {
    byte: u8,
    /// Of the whole run.
    len: usize,
    /// What the spans that are still open have of it.
    left: usize,
    /// It could also have closed a span.
    both: bool,
    /// The mark after that of the innermost of those spans.
    end: usize,
}

#[derive(Default)]
struct Link {
    /// The number of openers outside it.
    base: usize,
    /// The number of openers in it of each [`kind`].
    openers: [usize; 9],
}

/// The kinds of runs that [`may_match`] can tell apart.
fn kind(byte: u8, len: usize) -> usize {
    let marker = match byte {
        b'*' => 0,
        b'_' => 3,
        _ => 6,
    };
    marker + len % 3
}

/// Whether two runs can match if either can both open and close.
fn may_match(byte: u8, closer: usize, opener: usize) -> bool {
    if byte == b'~' {
        closer == opener
    } else {
        !(closer + opener).is_multiple_of(3) || closer.is_multiple_of(3)
    }
}
