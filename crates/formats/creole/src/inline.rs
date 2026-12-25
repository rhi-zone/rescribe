//! Inline parsing: one left-to-right pass over (part of) a line.

use std::borrow::Cow;

use crate::ast::{LinkSyntax, Severity};
use crate::machine::{MAX_NESTING, Machine, Mark, Sink, Source, is_blank, skip_blanks, trim_end};

/// What ends the content besides the end of the range.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    End,
    /// Table cells.
    Pipe,
    /// Definition terms, outside inline markup.
    Colon,
    /// Link descriptions: runs to the end, but only images are markup.
    Description,
}

/// Which closers are known not to occur in the rest of the line, so that a
/// line full of openers isn't searched again for each one.
#[derive(Default)]
pub(crate) struct Closers {
    no_nowiki: bool,
    no_placeholder: bool,
    no_plugin: bool,
    link: Bracket,
    image: Bracket,
}

#[derive(Default)]
struct Bracket {
    no_close: bool,
    no_unescaped_close: bool,
}

struct Bracketed<'a> {
    url: &'a str,
    /// Byte range of what follows the first `|`.
    label: Option<(usize, usize)>,
    next: usize,
}

impl Bracket {
    /// Match `url]]` or `url|label]]` from `from`. `pair` is a doubled opener
    /// byte and a doubled closer byte.
    fn find<'a>(&mut self, t: &'a str, from: usize, pair: (u8, u8)) -> Option<Bracketed<'a>> {
        if self.no_close {
            return None;
        }
        let b = t.as_bytes();
        let doubled = |i: usize, c: u8| b[i] == c && b.get(i + 1) == Some(&c);
        let mut i = from;
        loop {
            if i >= b.len() {
                self.no_close = true;
                return None;
            }
            if doubled(i, pair.1) {
                return Some(Bracketed {
                    url: &t[from..i],
                    label: None,
                    next: i + 2,
                });
            }
            // Stopping at the next opener also bounds the search: no byte is
            // scanned for two openers.
            if doubled(i, pair.0) {
                return None;
            }
            if b[i] == b'|' {
                break;
            }
            i += 1;
        }
        if self.no_unescaped_close {
            return None;
        }
        let url = &t[from..i];
        let start = i + 1;
        i = start;
        while i < b.len() {
            if b[i] == b'~' {
                i += 2;
            } else if doubled(i, pair.1) {
                return Some(Bracketed {
                    url,
                    label: Some((start, i)),
                    next: i + 2,
                });
            } else {
                i += 1;
            }
        }
        self.no_unescaped_close = true;
        None
    }
}

/// Split `description -> url`, giving the range of the description. The last
/// arrow counts, since a URL can't contain one.
pub(crate) fn split_arrow(t: &str) -> Option<(usize, usize, &str)> {
    let arrow = t.rfind("->")?;
    let from = skip_blanks(t.as_bytes(), 0);
    let to = trim_end(&t[..arrow]).len();
    let url = trim_end(&t[skip_blanks(t.as_bytes(), arrow + 2)..]);
    (from < to && !url.is_empty()).then_some((from, to, url))
}

/// Find `closer` (equal bytes); a longer run belongs to the content except for
/// its end.
fn find_run(t: &str, from: usize, closer: &str, none_left: &mut bool) -> Option<usize> {
    if *none_left {
        return None;
    }
    let Some(found) = t[from..].find(closer) else {
        *none_left = true;
        return None;
    };
    let mut at = from + found;
    while t.as_bytes().get(at + closer.len()) == Some(&closer.as_bytes()[0]) {
        at += 1;
    }
    Some(at)
}

const SCHEMES: [&str; 3] = ["https://", "http://", "ftp://"];

fn is_url_end(c: char) -> bool {
    c.is_whitespace() || c.is_control() || "<>\"|[]{}\\".contains(c)
}

/// The open mark that can be closed next, if any; the closer of another one
/// would open a new mark instead.
pub(crate) fn innermost(marks: &[Mark]) -> &[Mark] {
    &marks[marks.len().saturating_sub(1)..]
}

/// Whether `~c` ends a URL that the character `c` alone wouldn't.
pub(crate) fn ends_url_escaped(c: char, open: &[Mark]) -> bool {
    // Lets text have `,,` after a URL as `~,,`.
    c == ',' || open.iter().any(|mark| mark.delimiter().starts_with(c))
}

/// Length of the free-standing URL at the start of `t`. Stops before
/// what would close one of the `open` marks, and before a `~` that escapes
/// something.
pub(crate) fn url_len(t: &str, open: &[Mark]) -> Option<usize> {
    let scheme = SCHEMES.iter().find(|s| {
        t.as_bytes()
            .get(..s.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(s.as_bytes()))
    })?;
    let mut end = t.len();
    for (i, c) in t.char_indices().skip(scheme.len()) {
        let rest = &t[i..];
        let closes = |s: &str| open.iter().any(|mark| s.starts_with(mark.delimiter()));
        let stop = match c {
            '*' | '/' | '#' | '^' | ',' | '_' => {
                // Of a longer run, the last two close the mark, so that a URL can
                // end in a slash inside italics.
                closes(rest) && !rest[2..].starts_with(c)
            }
            '~' => {
                let escaped = rest[1..].chars().next();
                escaped.is_none_or(|n| n == '~' || is_url_end(n) || ends_url_escaped(n, open))
            }
            _ => is_url_end(c),
        };
        if stop {
            end = i;
            break;
        }
    }
    // Trailing punctuation isn't part of the URL, nor is a closing
    // parenthesis that was opened before it.
    let mut unopened = 0isize;
    for b in t.as_bytes()[..end].iter() {
        match b {
            b'(' => unopened -= 1,
            b')' => unopened += 1,
            _ => {}
        }
    }
    while end > scheme.len() {
        match t.as_bytes()[end - 1] {
            b',' | b'.' | b'?' | b'!' | b':' | b';' | b'"' | b'\'' => {}
            b')' if unopened > 0 => unopened -= 1,
            _ => break,
        }
        end -= 1;
    }
    (end > scheme.len()).then_some(end)
}

/// How much of what follows a URL is punctuation that was trimmed off it.
pub(crate) fn trimmed_punctuation(rest: &str) -> usize {
    rest.bytes().take_while(|b| b",.?!:;')".contains(b)).count()
}

/// Whether a URL can't start right after `c`.
pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// `//` right after these isn't italics, even when no URL follows.
pub(crate) fn after_scheme(before: &str) -> bool {
    ["http:", "https:", "ftp:"].iter().any(|s| {
        before
            .len()
            .checked_sub(s.len())
            .is_some_and(|at| before.as_bytes()[at..].eq_ignore_ascii_case(s.as_bytes()))
    })
}

fn char_len(t: &str, i: usize) -> usize {
    t[i..].chars().next().map_or(1, char::len_utf8)
}

/// Resolve `~` escapes, which don't apply inside URLs.
fn unescape(t: &str) -> Cow<'_, str> {
    if !t.contains('~') {
        return Cow::Borrowed(t);
    }
    let mut out = String::with_capacity(t.len());
    let mut i = 0;
    let mut prev = None;
    while let Some(c) = t[i..].chars().next() {
        let n = c.len_utf8();
        if c == '~'
            && let Some(escaped) = t[i + 1..].chars().next()
            && !(escaped.is_ascii() && is_blank(escaped as u8))
        {
            out.push(escaped);
            i += 1 + escaped.len_utf8();
            prev = Some(escaped);
            continue;
        }
        let len = match c {
            'h' | 'H' | 'f' | 'F' if !prev.is_some_and(is_word) => url_len(&t[i..], &[]),
            _ => None,
        }
        .unwrap_or(n);
        out.push_str(&t[i..i + len]);
        i += len;
        prev = t[..i].chars().next_back();
    }
    Cow::Owned(out)
}

/// Text collected so far, borrowed for as long as it is one input slice.
#[derive(Default)]
struct TextRun {
    /// Input range covered, including escape characters.
    span: Option<(usize, usize)>,
    from: usize,
    to: usize,
    owned: Option<String>,
}

impl TextRun {
    /// Add `t[from..to]`, whose source starts at `start`.
    fn push(&mut self, t: &str, start: usize, from: usize, to: usize) {
        match &mut self.span {
            None => {
                self.span = Some((start, to));
                (self.from, self.to) = (from, to);
                return;
            }
            Some(span) => span.1 = to,
        }
        if let Some(owned) = &mut self.owned {
            owned.push_str(&t[from..to]);
        } else if self.to == from {
            self.to = to;
        } else {
            let mut owned = t[self.from..self.to].to_string();
            owned.push_str(&t[from..to]);
            self.owned = Some(owned);
        }
    }

    fn flush<'a, S: Sink<'a>>(&mut self, src: &Source<'a>, trim: bool, sink: &mut S) {
        let run = std::mem::take(self);
        let Some((start, end)) = run.span else { return };
        let mut text = match run.owned {
            Some(s) => Cow::Owned(s),
            None => Cow::Borrowed(&src.text[run.from..run.to]),
        };
        let full = text.len();
        if trim {
            text = match text {
                Cow::Borrowed(s) => Cow::Borrowed(trim_end(s)),
                Cow::Owned(mut s) => {
                    s.truncate(trim_end(&s).len());
                    Cow::Owned(s)
                }
            };
        }
        if !text.is_empty() {
            // Blanks can't be escaped, so each trimmed one is one input byte.
            let span = src.span(start, end - (full - text.len()));
            sink.text(text, span);
        }
    }
}

impl Machine {
    /// Parse `src.text[i..end]` up to `stop`, returning where it stopped.
    /// Markers still open then stay open.
    pub(crate) fn inline<'a, S: Sink<'a>>(
        &mut self,
        src: &Source<'a>,
        mut i: usize,
        end: usize,
        stop: Stop,
        closers: &mut Closers,
        sink: &mut S,
    ) -> usize {
        let t: &'a str = &src.text[..end];
        let b = t.as_bytes();
        let full = stop != Stop::Description;
        let mut run = TextRun::default();
        // End of the last free-standing URL. One ending in `http` doesn't make
        // a scheme of the colon after it.
        let mut url_end = 0;
        // End of the punctuation trimmed off that URL, where `,,` is text.
        let mut url_tail = 0;
        while i < end {
            let c = b[i];
            let second = b.get(i + 1) == Some(&c);
            let third = second && b.get(i + 2) == Some(&c);
            match c {
                b'|' if stop == Stop::Pipe => break,
                b':' if stop == Stop::Colon && self.marks.is_empty() => break,
                b'~' if b.get(i + 1).is_some_and(|&next| !is_blank(next)) => {
                    let len = self
                        .url_at(t, i + 1, full)
                        .unwrap_or_else(|| char_len(t, i + 1));
                    run.push(t, i, i + 1, i + 1 + len);
                    i += 1 + len;
                    continue;
                }
                b'\\' if full && second => {
                    run.flush(src, false, sink);
                    sink.line_break(src.span(i, i + 2));
                    i += 2;
                    continue;
                }
                b'{' if full && third => {
                    if let Some(close) = find_run(t, i + 3, "}}}", &mut closers.no_nowiki) {
                        run.flush(src, false, sink);
                        sink.code(&t[i + 3..close], src.span(i, close + 3));
                        i = close + 3;
                        continue;
                    }
                    unclosed(src, i, 3, sink);
                }
                b'<' if full && third => {
                    if let Some(close) = find_run(t, i + 3, ">>>", &mut closers.no_placeholder) {
                        run.flush(src, false, sink);
                        sink.placeholder(&t[i + 3..close], src.span(i, close + 3));
                        i = close + 3;
                        continue;
                    }
                    unclosed(src, i, 3, sink);
                }
                b'<' if full && second && !third => {
                    if let Some(close) = find_run(t, i + 2, ">>", &mut closers.no_plugin) {
                        run.flush(src, false, sink);
                        sink.plugin(&t[i + 2..close], src.span(i, close + 2));
                        i = close + 2;
                        continue;
                    }
                    unclosed(src, i, 2, sink);
                }
                // Nowiki isn't recognized in descriptions, nor is an image
                // found inside its braces.
                b'{' if !full && third => {
                    let len = b[i..].iter().take_while(|&&b| b == b'{').count();
                    run.push(t, i, i, i + len);
                    i += len;
                    continue;
                }
                b'{' if second && !third => {
                    if let Some(found) = closers.image.find(t, i + 2, (b'{', b'}')) {
                        run.flush(src, false, sink);
                        let alt = found.label.map(|(from, to)| unescape(&t[from..to]));
                        sink.image(found.url, alt, src.span(i, found.next));
                        i = found.next;
                        continue;
                    }
                    unclosed(src, i, 2, sink);
                }
                b'[' if full && second && !third => {
                    if let Some(found) = closers.link.find(t, i + 2, (b'[', b']')) {
                        run.flush(src, false, sink);
                        let next = found.next;
                        self.link(src, i, found, sink);
                        i = next;
                        continue;
                    }
                    unclosed(src, i, 2, sink);
                }
                b',' if second && i < url_tail => {
                    run.push(t, i, i, i + 2);
                    i += 2;
                    continue;
                }
                b'/' if full && second && after_scheme(&t[url_end..i]) => {
                    run.push(t, i, i, i + 2);
                    i += 2;
                    continue;
                }
                b'*' | b'/' | b'#' | b'^' | b',' | b'_' if full && second => {
                    if let Some(mark) = Mark::from_byte(c)
                        && self.toggle(mark, src, i, &mut run, sink)
                    {
                        i += 2;
                        continue;
                    }
                }
                b'h' | b'H' | b'f' | b'F' if !t[..i].chars().next_back().is_some_and(is_word) => {
                    if let Some(len) = self.url_at(t, i, full) {
                        if full {
                            run.flush(src, false, sink);
                            sink.start_link(&t[i..i + len], LinkSyntax::Free, src.pos(i));
                            sink.end_link(src.pos(i + len));
                            url_end = i + len;
                            url_tail = url_end;
                            if self.marks.last() != Some(&Mark::Subscript) {
                                url_tail += trimmed_punctuation(&t[url_end..]);
                            }
                        } else {
                            run.push(t, i, i, i + len);
                        }
                        i += len;
                        continue;
                    }
                }
                _ => {}
            }
            let len = char_len(t, i);
            run.push(t, i, i, i + len);
            i += len;
        }
        run.flush(src, full, sink);
        i
    }

    fn link<'a, S: Sink<'a>>(
        &mut self,
        src: &Source<'a>,
        at: usize,
        found: Bracketed<'a>,
        sink: &mut S,
    ) {
        let arrow = match found.label {
            None => split_arrow(found.url),
            Some(_) => None,
        };
        let (url, syntax, description) = match arrow {
            Some((from, to, url)) => {
                let start = at + 2;
                (url, LinkSyntax::Arrow, Some((start + from, start + to)))
            }
            None => (found.url, LinkSyntax::Bracketed, found.label),
        };
        sink.start_link(url, syntax, src.pos(at));
        if let Some((from, to)) = description {
            let mut closers = Closers::default();
            self.inline(src, from, to, Stop::Description, &mut closers, sink);
        }
        sink.end_link(src.pos(found.next));
    }

    fn url_at(&self, t: &str, i: usize, full: bool) -> Option<usize> {
        match t.as_bytes()[i] {
            b'h' | b'H' | b'f' | b'F' => {
                url_len(&t[i..], if full { innermost(&self.marks) } else { &[] })
            }
            _ => None,
        }
    }

    /// Creole forbids overlapping markup, so a marker closes only
    /// the innermost open one and otherwise opens a new one, as in Pandoc.
    fn toggle<'a, S: Sink<'a>>(
        &mut self,
        mark: Mark,
        src: &Source<'a>,
        at: usize,
        run: &mut TextRun,
        sink: &mut S,
    ) -> bool {
        if self.marks.last() == Some(&mark) {
            run.flush(src, false, sink);
            self.marks.pop();
            sink.end_mark(mark, src.pos(at + 2));
        } else if self.marks.len() < MAX_NESTING {
            run.flush(src, false, sink);
            self.marks.push(mark);
            sink.start_mark(mark, src.pos(at));
        } else {
            crate::machine::too_deep(src.span(at, at + 2), sink);
            return false;
        }
        true
    }
}

fn unclosed<'a, S: Sink<'a>>(src: &Source<'a>, at: usize, len: usize, sink: &mut S) {
    sink.diagnostic(
        src.span(at, at + len),
        Severity::Warning,
        "creole::unclosed",
        "brackets are not closed on its line; kept as text",
    );
}
