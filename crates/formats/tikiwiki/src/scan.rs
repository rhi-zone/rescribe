//! Finds the constructs whose content hides markup: `~np~` and its relatives,
//! and plugins. They are found before anything else because they may contain
//! line breaks, blank lines and any delimiter.
//!
//! Plugins are matched as Tiki's `WikiParser_PluginMatcher` does: a closer
//! belongs to the innermost open plugin, and is ignored if that has another
//! name. A plugin left open at the end is text, and so are the closers of the
//! plugins around it.

use crate::syntax::{self, VERBATIM};

/// A window onto the input. Positions are always offsets into the whole
/// input; `base` is the offset at which `text` starts.
#[derive(Clone, Copy)]
pub(crate) struct Window<'a> {
    pub(crate) text: &'a str,
    pub(crate) base: usize,
}

impl<'a> Window<'a> {
    pub(crate) fn slice(&self, start: usize, end: usize) -> &'a str {
        &self.text[start - self.base..end - self.base]
    }

    pub(crate) fn find(&self, needle: &str, start: usize, end: usize) -> Option<usize> {
        self.slice(start, end).find(needle).map(|p| start + p)
    }

    /// Shrink a range to leave out blanks and line breaks at its ends.
    pub(crate) fn trim(&self, start: usize, end: usize) -> (usize, usize) {
        let s = self.slice(start, end);
        let s = s.trim_end_matches(is_blank);
        let end = start + s.len();
        (end - s.trim_start_matches(is_blank).len(), end)
    }

    pub(crate) fn is_blank(&self, start: usize, end: usize) -> bool {
        self.slice(start, end).chars().all(is_blank)
    }

    /// Whether an odd number of backslashes precedes `at`.
    fn is_escaped(&self, at: usize) -> bool {
        let before = &self.text.as_bytes()[..at - self.base];
        before.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1
    }
}

pub(crate) fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtomKind {
    /// Index into [`VERBATIM`].
    Verbatim(usize),
    Plugin {
        has_body: bool,
    },
}

/// A construct found by the scan. Those in the body of a plugin follow it in
/// the list, which is ordered by `start`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Atom {
    pub(crate) kind: AtomKind,
    pub(crate) start: usize,
    /// 0 as long as the closer has not been seen.
    pub(crate) end: usize,
    pub(crate) name: (usize, usize),
    pub(crate) args: (usize, usize),
    pub(crate) body: (usize, usize),
}

/// `{NAME(args)}`, `{NAME(args) /}` or `{name args}`.
#[derive(Clone, Copy)]
pub(crate) struct Tag {
    pub(crate) name: (usize, usize),
    pub(crate) args: (usize, usize),
    pub(crate) end: usize,
    /// Whether a body and `{NAME}` follow.
    pub(crate) has_body: bool,
}

pub(crate) enum TagState {
    /// Not a tag.
    None,
    /// The `}` that would end it has not been seen.
    Unfinished,
    Tag(Tag),
}

/// Finds the `}` that ends a plugin tag: the first one with an even number of
/// `"` before it, counted from the tag's name. Remembers what it found for
/// both parities, so asking at increasing positions is linear overall.
#[derive(Clone, Copy)]
pub(crate) struct TagEnds {
    at: usize,
    odd: bool,
    cursors: [Option<Cursor>; 2],
}

#[derive(Clone, Copy)]
struct Cursor {
    at: usize,
    odd: bool,
    found: Option<usize>,
}

impl TagEnds {
    fn new(start: usize) -> Self {
        TagEnds {
            at: start,
            odd: false,
            cursors: [None; 2],
        }
    }

    fn is_quote(w: Window<'_>, at: usize) -> bool {
        let bytes = w.text.as_bytes();
        let i = at - w.base;
        bytes[i] == b'"' && (i == 0 || bytes[i - 1] != b'\\')
    }

    fn next(&mut self, w: Window<'_>, from: usize, end: usize) -> Option<usize> {
        if self.at < w.base {
            *self = TagEnds::new(from);
        }
        while self.at < from {
            self.odd ^= Self::is_quote(w, self.at);
            self.at += 1;
        }
        let want = self.odd;
        let cursor = self.cursors[want as usize].get_or_insert(Cursor {
            at: self.at,
            odd: want,
            found: None,
        });
        if let Some(found) = cursor.found.filter(|&f| f >= from) {
            return Some(found);
        }
        cursor.found = None;
        if cursor.at < self.at {
            cursor.at = self.at;
            cursor.odd = self.odd;
        }
        while cursor.at < end {
            let at = cursor.at;
            cursor.at += 1;
            if Self::is_quote(w, at) {
                cursor.odd = !cursor.odd;
            } else if at >= from && cursor.odd == want && w.text.as_bytes()[at - w.base] == b'}' {
                cursor.found = Some(at);
                return Some(at);
            }
        }
        None
    }
}

/// Finds the next occurrence of a needle before `end`, which only changes
/// from line to line. Asking at increasing positions is linear overall.
struct LineFinder {
    needle: &'static str,
    from: usize,
    end: usize,
    found: Option<usize>,
}

impl LineFinder {
    fn new(needle: &'static str) -> Self {
        LineFinder {
            needle,
            from: 0,
            end: 0,
            found: None,
        }
    }

    fn next(&mut self, w: Window<'_>, from: usize, end: usize) -> Option<usize> {
        let known =
            self.end == end && self.from <= from && self.found.is_none_or(|found| found >= from);
        if !known {
            self.from = from;
            self.end = end;
            self.found = w.find(self.needle, from, end);
        }
        self.found
    }
}

/// Finds where links end, whose `|` don't delimit table cells.
pub(crate) struct Links {
    link: LineFinder,
    wiki: LineFinder,
}

impl Links {
    pub(crate) fn new() -> Self {
        Links {
            link: LineFinder::new("]"),
            wiki: LineFinder::new("))"),
        }
    }

    /// `at` holds a `[` or a `(`, and `end` is the end of its line. Returns
    /// where to read on, and the end of the link if there is one.
    pub(crate) fn skip(&mut self, w: Window<'_>, at: usize, end: usize) -> (usize, Option<usize>) {
        let rest = w.slice(at, end);
        if rest.starts_with('(') {
            let close = syntax::wiki_link_opener(rest).and_then(|_| self.wiki.next(w, at, end));
            return (at + 1, close.map(|p| p + 2));
        }
        let run = rest.len() - rest.trim_start_matches('[').len();
        if run > 1 {
            return (at + run, None);
        }
        (at + 1, self.link.next(w, at, end).map(|p| p + 1))
    }
}

#[derive(Clone, Copy)]
enum Open {
    /// Read as a block; its end tag is reported rather than recorded.
    Container(&'static str),
    /// Index into the atoms.
    Plugin(usize),
    /// Never closed. It is text, but what is around it can't be closed.
    Dead,
}

enum Pending {
    /// Index into [`VERBATIM`] of a section without its closer, and its
    /// start.
    Verbatim(usize, usize),
    /// The start of a tag without its `}`.
    Tag(usize),
}

/// Where a scan should stop, other than at the end.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Until {
    End,
    /// At a `||` that is not before this position.
    Pipes(usize),
    /// After the first complete atom.
    Atom,
}

pub(crate) enum Stop {
    End,
    /// The end tag of the innermost container is here.
    ContainerEnd {
        start: usize,
        end: usize,
    },
    Pipes(usize),
    Atom,
    /// What looked like a tag over several lines is none. The lines have to
    /// be read again from here.
    Back(usize),
}

/// Scans the input for atoms. It takes the input piece by piece; what has no
/// closer yet stays open until the next piece.
///
/// Whether something open is text is only known at the end of the input.
/// [`Lexer::resolve`] then finds out for everything read since at once, so
/// that this part has to be read again only once.
pub(crate) struct Lexer {
    /// Everything before this has been scanned.
    pub(crate) at: usize,
    stack: Vec<Open>,
    /// How many of `stack` are plugins.
    plugins: usize,
    pending: Option<Pending>,
    ends: TagEnds,
    /// The end of the input seen so far, also when it is read again.
    seen: usize,
    /// The input is complete, and the next two are set.
    resolved: bool,
    /// Starts of the plugins that are never closed.
    dead: Vec<usize>,
    /// For each of [`VERBATIM`], from where on there is no closer.
    unclosed_from: [usize; VERBATIM.len()],
    /// Openers read as text, not yet taken by [`Lexer::take_unclosed`].
    unclosed: Vec<usize>,
    reported: usize,
    links: Links,
    /// The end of the current link.
    link_end: usize,
}

impl Default for Lexer {
    fn default() -> Self {
        Lexer {
            at: 0,
            stack: Vec::new(),
            plugins: 0,
            pending: None,
            ends: TagEnds::new(0),
            seen: 0,
            resolved: false,
            dead: Vec::new(),
            unclosed_from: [usize::MAX; VERBATIM.len()],
            unclosed: Vec::new(),
            reported: 0,
            links: Links::new(),
            link_end: 0,
        }
    }
}

impl Lexer {
    /// Whether what follows `at` is inside something not complete yet.
    pub(crate) fn is_open(&self, at: usize) -> bool {
        self.pending.is_some() || self.plugins > 0 || self.at > at
    }

    pub(crate) fn is_resolved(&self) -> bool {
        self.resolved
    }

    /// Start a unit of its own at `at`.
    pub(crate) fn start(&mut self, at: usize) {
        self.at = at;
        self.pending = None;
        self.link_end = 0;
    }

    pub(crate) fn tag_ends(&self) -> TagEnds {
        self.ends
    }

    /// Go back to `at`, where [`Lexer::tag_ends`] was `ends`.
    pub(crate) fn rewind(&mut self, at: usize, ends: TagEnds) {
        self.start(at);
        self.ends = ends;
    }

    /// Input up to `end` is available.
    pub(crate) fn see(&mut self, end: usize) {
        self.seen = self.seen.max(end);
    }

    /// Wait for the end of the tag at `at`.
    pub(crate) fn wait_for_tag(&mut self, at: usize) {
        self.at = at;
        self.pending = Some(Pending::Tag(at));
    }

    pub(crate) fn open_container(&mut self, name: &'static str) {
        self.stack.push(Open::Container(name));
    }

    /// Close the container whose end tag [`Stop::ContainerEnd`] or
    /// [`Lexer::container_end`] found.
    pub(crate) fn close_container(&mut self) {
        self.stack.pop();
    }

    /// The end of the tag at `at` if it closes the innermost container.
    pub(crate) fn container_end(&self, w: Window<'_>, at: usize, end: usize) -> Option<usize> {
        let name = syntax::end_tag(w.slice(at, end))?;
        matches!(self.stack.last(), Some(Open::Container(n)) if *n == name)
            .then(|| at + name.len() + 2)
    }

    /// Whether the plugin or verbatim section at `at` is never closed. Asked
    /// when it is found; before the end of the input the answer is no.
    pub(crate) fn is_dead(&self, w: Window<'_>, at: usize) -> bool {
        match verbatim(w, at) {
            Some(index) => at >= self.unclosed_from[index],
            None => self.dead.binary_search(&at).is_ok(),
        }
    }

    /// The openers read as text since the last call.
    pub(crate) fn take_unclosed(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.unclosed)
    }

    /// Skip an opener that is text.
    fn skip_unclosed(&mut self, at: usize, to: usize) {
        if at >= self.reported {
            self.unclosed.push(at);
            self.reported = at + 1;
        }
        self.at = to;
    }

    /// The tag at `at`, which holds a `{`. `end` is the end of its line, or
    /// of a later one.
    pub(crate) fn tag(&mut self, w: Window<'_>, at: usize, end: usize) -> TagState {
        let Some(name) = syntax::plugin_name(w.slice(at + 1, end)) else {
            return TagState::None;
        };
        let name_end = at + 1 + name.len();
        let next = w.slice(name_end, end).chars().next().unwrap_or('\n');
        let short = syntax::is_short_plugin(name);
        if !(next == '(' || short && (next == '}' || is_blank(next))) {
            return TagState::None;
        }
        let Some(close) = self.ends.next(w, name_end, self.seen.max(end)) else {
            return TagState::Unfinished;
        };
        let name = (at + 1, name_end);
        let end = close + 1;
        if short {
            return TagState::Tag(Tag {
                name,
                args: w.trim(name_end, close),
                end,
                has_body: false,
            });
        }
        let inside = w.slice(name_end + 1, close);
        let (inside, has_body) = match inside.strip_suffix('/') {
            Some(s) if s.trim_end_matches(is_blank).ends_with(')') => (s, false),
            _ => (inside, true),
        };
        let Some(args) = inside.trim_end_matches(is_blank).strip_suffix(')') else {
            return TagState::None;
        };
        TagState::Tag(Tag {
            name,
            args: (name_end + 1, name_end + 1 + args.len()),
            end,
            has_body,
        })
    }

    /// Scan on to `end`, which is the end of a line, and collect the atoms.
    pub(crate) fn scan(
        &mut self,
        w: Window<'_>,
        end: usize,
        until: Until,
        atoms: &mut Vec<Atom>,
    ) -> Stop {
        let pipes = matches!(until, Until::Pipes(_));
        let special =
            |b: &u8| matches!(b, b'~' | b'{') || (pipes && matches!(b, b'|' | b'[' | b'('));
        loop {
            match self.pending.take() {
                Some(Pending::Verbatim(index, start)) => {
                    if !self.close_verbatim(w, end, index, start, atoms) {
                        return Stop::End;
                    }
                }
                Some(Pending::Tag(start)) => {
                    if let Some(stop) = self.open_plugin(w, start, end, true, atoms) {
                        return stop;
                    }
                }
                None => {
                    if self.at >= end {
                        return Stop::End;
                    }
                    let bytes = w.slice(self.at, end).as_bytes();
                    let Some(p) = bytes.iter().position(special) else {
                        self.at = end;
                        return Stop::End;
                    };
                    self.at += p;
                    let at = self.at;
                    match bytes[p] {
                        b'~' => self.tilde(w, end),
                        b'{' => {
                            if let Some(stop) = self.brace(w, end, atoms) {
                                return stop;
                            }
                        }
                        b'|' => {
                            let double = bytes.get(p + 1) == Some(&b'|') && !w.is_escaped(at);
                            self.at += 1 + double as usize;
                            if double
                                && self.plugins == 0
                                && at >= self.link_end
                                && matches!(until, Until::Pipes(from) if at >= from)
                            {
                                return Stop::Pipes(at);
                            }
                        }
                        _ if at < self.link_end => self.at += 1,
                        _ => {
                            let (next, link_end) = self.links.skip(w, at, end);
                            self.at = next;
                            self.link_end = link_end.unwrap_or(0);
                        }
                    }
                }
            }
            let complete = self.pending.is_none() && self.plugins == 0 && !atoms.is_empty();
            if until == Until::Atom && complete {
                return Stop::Atom;
            }
        }
    }

    fn tilde(&mut self, w: Window<'_>, end: usize) {
        let at = self.at;
        match verbatim(w, at) {
            None => self.at += syntax::tilde_len(w.slice(at, end)),
            Some(index) if at >= self.unclosed_from[index] => self.skip_unclosed(at, at + 1),
            Some(index) => {
                self.pending = Some(Pending::Verbatim(index, at));
                self.at = at + VERBATIM[index].0.len();
            }
        }
    }

    fn close_verbatim(
        &mut self,
        w: Window<'_>,
        end: usize,
        index: usize,
        start: usize,
        atoms: &mut Vec<Atom>,
    ) -> bool {
        let (opener, closer) = VERBATIM[index];
        let from = self.at.min(end);
        let Some(close) = w.find(closer, from, end) else {
            self.at = self.at.max(end);
            self.pending = Some(Pending::Verbatim(index, start));
            return false;
        };
        self.at = close + closer.len();
        atoms.push(Atom {
            kind: AtomKind::Verbatim(index),
            start,
            end: self.at,
            name: (start, start),
            args: (start, start),
            body: (start + opener.len(), close),
        });
        true
    }

    fn brace(&mut self, w: Window<'_>, end: usize, atoms: &mut Vec<Atom>) -> Option<Stop> {
        let start = self.at;
        let Some(name) = syntax::end_tag(w.slice(start, end)) else {
            return self.open_plugin(w, start, end, false, atoms);
        };
        let tag_end = start + name.len() + 2;
        match self.stack.last() {
            Some(Open::Container(n)) if *n == name => {
                return Some(Stop::ContainerEnd {
                    start,
                    end: tag_end,
                });
            }
            Some(&Open::Plugin(index)) => {
                let atom = &mut atoms[index];
                if w.slice(atom.name.0, atom.name.1) == name {
                    atom.body.1 = start;
                    atom.end = tag_end;
                    self.stack.pop();
                    self.plugins -= 1;
                    self.at = tag_end;
                    return None;
                }
            }
            _ => {}
        }
        self.at += 1;
        None
    }

    /// `again` is set when earlier lines have been read in the hope that a
    /// tag starts here.
    fn open_plugin(
        &mut self,
        w: Window<'_>,
        start: usize,
        end: usize,
        again: bool,
        atoms: &mut Vec<Atom>,
    ) -> Option<Stop> {
        let tag = match self.tag(w, start, end) {
            TagState::None => {
                self.at = start + 1;
                return again.then_some(Stop::Back(start + 1));
            }
            TagState::Unfinished if self.resolved => {
                self.skip_unclosed(start, start + 1);
                return None;
            }
            TagState::Unfinished => {
                self.wait_for_tag(start);
                return Some(Stop::End);
            }
            TagState::Tag(tag) => tag,
        };
        if tag.has_body {
            if self.dead.binary_search(&start).is_ok() {
                self.stack.push(Open::Dead);
                self.skip_unclosed(start, tag.end);
                return None;
            }
            self.stack.push(Open::Plugin(atoms.len()));
            self.plugins += 1;
        }
        self.at = tag.end;
        atoms.push(Atom {
            kind: AtomKind::Plugin {
                has_body: tag.has_body,
            },
            start,
            end: if tag.has_body { 0 } else { tag.end },
            name: tag.name,
            args: tag.args,
            body: (tag.end, tag.end),
        });
        None
    }

    /// The input ends at `eof`, and something that started at or after
    /// `start` is open. Find out what is never closed, and go back to
    /// `start`.
    pub(crate) fn resolve(&mut self, w: Window<'_>, start: usize, eof: usize) {
        self.stack.truncate(self.stack.len() - self.plugins);
        self.plugins = 0;
        let mut probe = Lexer {
            at: start,
            stack: self.stack.clone(),
            ends: TagEnds::new(start),
            resolved: true,
            ..Lexer::default()
        };
        let mut atoms = Vec::new();
        probe.run(w, eof, &mut atoms);
        self.dead = probe.open_plugins(&atoms).collect();
        self.unclosed_from = probe.unclosed_from;
        self.resolved = true;
        self.rewind(start, TagEnds::new(start));
    }

    /// Scan to the end of the input, past the ends of containers.
    fn run(&mut self, w: Window<'_>, eof: usize, atoms: &mut Vec<Atom>) {
        loop {
            match self.scan(w, eof, Until::End, atoms) {
                Stop::ContainerEnd { end, .. } => {
                    self.stack.pop();
                    self.at = end;
                }
                _ => match self.pending.take() {
                    Some(Pending::Verbatim(index, start)) => {
                        self.unclosed_from[index] = start;
                        self.skip_unclosed(start, start + 1);
                    }
                    _ => return,
                },
            }
        }
    }

    fn open_plugins<'s>(&'s self, atoms: &'s [Atom]) -> impl Iterator<Item = usize> + 's {
        self.stack.iter().filter_map(|open| match open {
            Open::Plugin(index) => Some(atoms[*index].start),
            _ => None,
        })
    }
}

/// Index into [`VERBATIM`] of the section that starts at `at`.
fn verbatim(w: Window<'_>, at: usize) -> Option<usize> {
    let rest = &w.text.as_bytes()[at - w.base..];
    VERBATIM
        .iter()
        .position(|(opener, _)| rest.starts_with(opener.as_bytes()))
}

/// The atoms in a range, as if it was all of the input.
pub(crate) fn atoms_in(w: Window<'_>, start: usize, end: usize) -> Vec<Atom> {
    scan_all(w, start, end).0
}

/// [`atoms_in`], and whether everything that was opened is closed.
fn scan_all(w: Window<'_>, start: usize, end: usize) -> (Vec<Atom>, bool) {
    let mut lexer = Lexer {
        at: start,
        ends: TagEnds::new(start),
        resolved: true,
        ..Lexer::default()
    };
    let mut atoms = Vec::new();
    lexer.run(w, end, &mut atoms);
    atoms.retain(|a| a.end != 0);
    (atoms, lexer.plugins == 0 && lexer.unclosed.is_empty())
}

/// Whether `body` can be written between the tags of a plugin: everything
/// opened in it has to be closed in it, and nothing else.
#[cfg_attr(not(feature = "writer-streaming"), allow(dead_code))]
pub(crate) fn is_balanced(name: &str, body: &str) -> bool {
    let source = format!("{{{name}()}}{body}{{{name}}}");
    let w = Window {
        text: &source,
        base: 0,
    };
    let (atoms, closed) = scan_all(w, 0, source.len());
    closed && atoms.first().is_some_and(|a| a.end == source.len())
}
