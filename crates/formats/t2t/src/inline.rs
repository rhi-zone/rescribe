//! Inline parser. Marks never cross a line end, so it works on one line at a time.
//!
//! Follows the order of the reference implementation, which decides what wins when marks overlap:
//!
//! 1. ` `` `, `""` and `''` (first one on the line wins) and macros. Their content is opaque.
//! 2. Links, plain addresses and images.
//! 3. `**`, `//`, `__` and `--`, which can contain each other but not themselves.
//!
//! Each step hides what it found from the next one by overwriting it in a copy of the line.
//! Every search for a closing mark is remembered, which keeps the total time linear.

use std::ops::Range;

use crate::ast::{CellAlign, CommentKind, Span};
use crate::parse::{AreaKind, ListKind};

/// A mark that can contain other marks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Bold,
    Italic,
    Underline,
    Strikethrough,
}

/// Inlines whose contents are not parsed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leaf {
    Code,
    Verbatim,
    Tagged,
    Macro,
    Image,
}

/// Receives the inline constructs of a line, one method per construct.
///
/// See [`Sink`] for what the positions mean.
pub(crate) trait InlineSink<'a> {
    fn text(&mut self, text: &'a str, span: Span);
    fn leaf(&mut self, kind: Leaf, content: &'a str, span: Span);
    fn start_mark(&mut self, mark: Mark, at: usize);
    fn end_mark(&mut self, mark: Mark, at: usize);
    fn start_link(&mut self, url: &'a str, bare: bool, at: usize);
    fn end_link(&mut self, at: usize);
}

/// Receives what the parser finds, one method per construct.
///
/// Constructs with contents have a `start_*` method, which gets the position where the construct
/// starts, and an `end_*` method, which gets the position after it.
pub(crate) trait Sink<'a>: InlineSink<'a> {
    /// Title, author and date. The title is never empty.
    fn header(&mut self, fields: [Option<&str>; 3], span: Span);

    fn start_paragraph(&mut self, at: usize);
    fn end_paragraph(&mut self, at: usize);
    fn start_heading(&mut self, level: u8, numbered: bool, label: Option<&'a str>, at: usize);
    fn end_heading(&mut self, at: usize);
    fn start_quote(&mut self, at: usize);
    fn end_quote(&mut self, at: usize);
    fn start_list(&mut self, kind: ListKind, at: usize);
    fn end_list(&mut self, kind: ListKind, at: usize);
    fn start_term(&mut self, at: usize);
    fn end_term(&mut self, at: usize);
    /// A list item, or the description that follows a term.
    fn start_item(&mut self, kind: ListKind, at: usize);
    fn end_item(&mut self, kind: ListKind, at: usize);
    fn start_table(&mut self, centered: bool, at: usize);
    fn end_table(&mut self, at: usize);
    fn start_row(&mut self, header: bool, border: bool, at: usize);
    fn end_row(&mut self, at: usize);
    fn start_cell(&mut self, align: CellAlign, colspan: usize, at: usize);
    fn end_cell(&mut self, at: usize);
    fn rule(&mut self, marks: &'a str, span: Span);
    fn comment(&mut self, content: &'a str, kind: CommentKind, span: Span);
    fn one_line_area(&mut self, kind: AreaKind, content: &'a str, span: Span);
    /// A line of the area that is open. Only needed where the input doesn't stay available.
    fn area_line(&mut self, _line: &str) {}
    /// The end of an area. `content` is the part of the input with its lines.
    fn end_area(&mut self, kind: AreaKind, content: Range<usize>, span: Span);

    fn soft_break(&mut self, span: Span);

    fn diagnostic(&mut self, _code: &'static str, _message: &'static str, _span: Span) {}
}

/// Overwrites hidden bytes. Not whitespace, and not part of any mark or address.
const HIDDEN: u8 = 1;

const MACROS: &[&str] = &[
    "date",
    "mtime",
    "infile",
    "currentfile",
    "outfile",
    "appurl",
    "appname",
    "appversion",
    "target",
    "cmdline",
    "header1",
    "header2",
    "header3",
];

/// The answer to "where is the next X at or after `from`?", reusable for later positions up to the
/// answer.
#[derive(Clone, Copy, Default)]
struct Next(Option<(usize, Option<usize>)>);

impl Next {
    fn find(&mut self, from: usize, search: impl FnOnce(usize) -> Option<usize>) -> Option<usize> {
        if let Some((asked, answer)) = self.0
            && asked <= from
            && answer.is_none_or(|a| a >= from)
        {
            return answer;
        }
        let answer = search(from);
        self.0 = Some((from, answer));
        answer
    }
}

#[derive(Clone, Copy)]
enum AtomKind {
    Leaf(Leaf),
    BareLink,
    /// Byte ranges of the label and the address.
    Link {
        label: (usize, usize),
        url: (usize, usize),
    },
}

#[derive(Clone, Copy)]
struct Atom {
    start: usize,
    end: usize,
    kind: AtomKind,
}

/// The inline parser. Kept between lines only to reuse its buffers.
#[derive(Default)]
pub(crate) struct InlineParser {
    masked: Vec<u8>,
    opaque: Vec<Atom>,
    atoms: Vec<Atom>,
    next_close: [Next; 7],
    next_paren: Next,
    next_bracket: Next,
    next_blank_or_at: Next,
    /// For the last `]` looked at: its position, the last space before it, and whether the text
    /// between them is an address.
    target: Option<(usize, Option<usize>, bool)>,
    /// End of the last run of e-mail user name characters that turned out not to be an address.
    not_email_until: usize,
}

fn mark_index(byte: u8) -> Option<usize> {
    b"`\"'*/_-".iter().position(|&m| m == byte)
}

impl InlineParser {
    /// Find the opaque constructs, links and images of `line`.
    pub(crate) fn scan(&mut self, line: &str) {
        self.masked.clear();
        self.masked.extend_from_slice(line.as_bytes());
        self.opaque.clear();
        self.atoms.clear();
        self.next_close = Default::default();
        self.next_paren = Next::default();
        self.next_bracket = Next::default();
        self.next_blank_or_at = Next::default();
        self.target = None;
        self.not_email_until = 0;
        if may_have_markup(line) {
            self.scan_opaque(line);
            self.scan_links(line);
        }
    }

    /// `line` as scanned, with opaque constructs and links hidden.
    pub(crate) fn masked(&self) -> &[u8] {
        &self.masked
    }

    fn hide(&mut self, start: usize, end: usize) {
        self.masked[start..end].fill(HIDDEN);
    }

    /// If a mark opens at `at`, return where its construct ends (after the closing mark).
    ///
    /// Implements `MM([^\s](|.*?[^\s])M*)MM`: contents touch both marks, and extra mark characters
    /// next to the closing mark belong to the contents.
    fn mark_end(&mut self, line: &str, at: usize, limit: usize) -> Option<usize> {
        let mark = self.masked[at];
        let index = mark_index(mark)?;
        let content = at + 2;
        if content >= limit || self.masked[at + 1] != mark || blank_at(line, content) {
            return None;
        }
        let masked = &self.masked;
        let close = self.next_close[index].find(content + 1, |from| {
            (from..masked.len().saturating_sub(1))
                .find(|&i| masked[i] == mark && masked[i + 1] == mark && !blank_before(line, i))
        })?;
        if close + 2 > limit {
            return None;
        }
        let extra = self.masked[close + 2..limit]
            .iter()
            .take_while(|&&b| b == mark)
            .count();
        Some(close + 2 + extra)
    }

    fn scan_opaque(&mut self, line: &str) {
        let len = line.len();
        let mut i = 0;
        while i + 1 < len {
            let byte = self.masked[i];
            let found = match byte {
                b'`' => self
                    .mark_end(line, i, len)
                    .map(|e| (e, AtomKind::Leaf(Leaf::Code))),
                b'"' => self
                    .mark_end(line, i, len)
                    .map(|e| (e, AtomKind::Leaf(Leaf::Verbatim))),
                b'\'' => self
                    .mark_end(line, i, len)
                    .map(|e| (e, AtomKind::Leaf(Leaf::Tagged))),
                b'%' => self
                    .macro_end(line, i)
                    .map(|e| (e, AtomKind::Leaf(Leaf::Macro))),
                _ => None,
            };
            if let Some((end, kind)) = found {
                self.hide(i, end);
                self.opaque.push(Atom {
                    start: i,
                    end,
                    kind,
                });
                i = end;
            } else {
                i += 1;
            }
        }
    }

    fn macro_end(&mut self, line: &str, at: usize) -> Option<usize> {
        let end = macro_name_end(line, at)?;
        if line.as_bytes().get(end) == Some(&b'(')
            && let Some(close) = self
                .next_paren
                .find(end + 1, |from| find_byte(line.as_bytes(), from, b')'))
        {
            return Some(close + 1);
        }
        Some(end)
    }

    fn scan_links(&mut self, line: &str) {
        let len = line.len();
        let mut i = 0;
        while i < len {
            let byte = self.masked[i];
            let found = if byte == b'[' {
                self.bracket(line, i)
            } else if is_user_char(byte) && word_boundary(line, &self.masked, i) {
                self.address_end(line, i, len)
                    .map(|end| (end, AtomKind::BareLink))
            } else {
                None
            };
            if let Some((end, kind)) = found {
                self.hide(i, end);
                self.atoms.push(Atom {
                    start: i,
                    end,
                    kind,
                });
                i = end;
            } else {
                i += 1;
            }
        }
    }

    /// `[label address]`, `[[image] address]` or `[image]`.
    fn bracket(&mut self, line: &str, at: usize) -> Option<(usize, AtomKind)> {
        if self.masked.get(at + 1) == Some(&b'[')
            && let Some(image_end) = image_end(line, &self.masked, at + 1)
            && self.masked.get(image_end) == Some(&b' ')
            && let Some(close) = self.next_bracket(image_end + 1)
            && self.is_target(line, image_end + 1, close)
        {
            return Some((
                close + 1,
                AtomKind::Link {
                    label: (at + 1, image_end),
                    url: (image_end + 1, close),
                },
            ));
        }
        let close = self.next_bracket(at + 1)?;
        let (space, is_target) = match self.target {
            Some((c, space, is_target)) if c == close => (space, is_target),
            _ => {
                let space = self.masked[at + 1..close]
                    .iter()
                    .rposition(|&b| b == b' ')
                    .map(|p| at + 1 + p);
                let is_target = space.is_some_and(|s| self.is_target(line, s + 1, close));
                self.target = Some((close, space, is_target));
                (space, is_target)
            }
        };
        if let Some(space) = space
            && is_target
            && space > at + 1
        {
            return Some((
                close + 1,
                AtomKind::Link {
                    label: (at + 1, space),
                    url: (space + 1, close),
                },
            ));
        }
        image_end(line, &self.masked, at).map(|end| (end, AtomKind::Leaf(Leaf::Image)))
    }

    fn next_bracket(&mut self, from: usize) -> Option<usize> {
        let masked = &self.masked;
        self.next_bracket
            .find(from, |from| find_byte(masked, from, b']'))
    }

    /// Whether `start..end` is something `[label address]` can point to.
    fn is_target(&mut self, line: &str, start: usize, end: usize) -> bool {
        if start >= end {
            return false;
        }
        let bytes = &self.masked[start..end];
        let file = bytes.iter().take_while(|&&b| is_url_char(b)).count();
        if file == bytes.len()
            || (bytes[file] == b'#' && bytes[file + 1..].iter().all(|&b| is_anchor_char(b)))
        {
            return true;
        }
        self.address_end(line, start, end) == Some(end)
    }

    /// Where the URL or e-mail address that starts at `at` ends.
    fn address_end(&mut self, line: &str, at: usize, limit: usize) -> Option<usize> {
        self.url_end(line, at, limit)
            .or_else(|| self.email_end(line, at, limit))
    }

    fn url_end(&mut self, line: &str, at: usize, limit: usize) -> Option<usize> {
        let rest = &self.masked[at..limit];
        let protocol = [
            "https://",
            "http://",
            "ftp://",
            "news://",
            "telnet://",
            "gopher://",
            "wais://",
        ]
        .iter()
        .find(|p| starts_with_ignore_case(rest, p));
        if let Some(protocol) = protocol {
            let host = at + protocol.len();
            if let Some(after_login) = self.login_end(host, limit)
                && let Some(end) = self.url_rest(line, after_login, limit)
            {
                return Some(end);
            }
            return self.url_rest(line, host, limit);
        }
        let guess = ["www.", "www2.", "www3.", "ftp."]
            .iter()
            .find(|p| starts_with_ignore_case(rest, p))?;
        self.url_rest(line, at + guess.len(), limit)
    }

    /// `user@` or `user:password@`.
    fn login_end(&mut self, at: usize, limit: usize) -> Option<usize> {
        let user = self.masked[at..limit]
            .iter()
            .take_while(|&&b| is_user_char(b))
            .count();
        let end = at + user;
        if user == 0 || end >= limit {
            return None;
        }
        match self.masked[end] {
            b'@' => Some(end + 1),
            b':' => {
                let masked = &self.masked;
                let stop = self.next_blank_or_at.find(end + 1, |from| {
                    (from..masked.len()).find(|&i| matches!(masked[i], b' ' | b'@' | HIDDEN))
                })?;
                (stop < limit && self.masked[stop] == b'@').then_some(stop + 1)
            }
            _ => None,
        }
    }

    /// `domain/path?form#anchor`. The path ends at a word boundary, which leaves out punctuation
    /// that belongs to the sentence.
    fn url_rest(&self, line: &str, at: usize, limit: usize) -> Option<usize> {
        let bytes = &self.masked[..limit];
        let run = bytes[at.min(limit)..]
            .iter()
            .take_while(|&&b| is_url_char(b))
            .count();
        let mut end = (at + 1..=at + run)
            .rev()
            .find(|&e| word_boundary(line, &self.masked, e))?;
        while bytes.get(end) == Some(&b'/') {
            end += 1;
        }
        end = form_end(bytes, end);
        if bytes.get(end) == Some(&b'#') {
            end += 1;
            while bytes.get(end).is_some_and(|&b| is_anchor_char(b)) {
                end += 1;
            }
        }
        Some(end)
    }

    fn email_end(&mut self, line: &str, at: usize, limit: usize) -> Option<usize> {
        if at < self.not_email_until {
            return None;
        }
        let bytes = &self.masked[..limit];
        let mut at_sign = at;
        while bytes.get(at_sign).is_some_and(|&b| is_user_char(b)) {
            at_sign += 1;
        }
        let end = (at_sign > at && bytes.get(at_sign) == Some(&b'@'))
            .then(|| domain_end(line, bytes, at_sign + 1))
            .flatten();
        match end {
            Some(end) => Some(form_end(bytes, end)),
            None => {
                self.not_email_until = at_sign;
                None
            }
        }
    }

    /// Report the inlines of `start..end` of the scanned line. `offset` is the position of the line
    /// in the input. Ranges must be given in order.
    pub(crate) fn emit<'a>(
        &mut self,
        line: &'a str,
        start: usize,
        end: usize,
        offset: usize,
        sink: &mut impl InlineSink<'a>,
    ) {
        self.emit_marks(line, start, end, offset, 0, sink);
    }

    /// `active` has a bit for each mark that is open. An open mark can't open again, which also
    /// limits the recursion to four levels.
    fn emit_marks<'a>(
        &mut self,
        line: &'a str,
        start: usize,
        end: usize,
        offset: usize,
        active: u8,
        sink: &mut impl InlineSink<'a>,
    ) {
        let mut opaque = self.opaque.partition_point(|a| a.start < start);
        let mut atom = self.atoms.partition_point(|a| a.start < start);
        let mut text = start;
        let mut i = start;
        while i < end {
            let byte = self.masked[i];
            if byte == HIDDEN {
                while self.atoms.get(atom).is_some_and(|a| a.start < i) {
                    atom += 1;
                }
                while self.opaque.get(opaque).is_some_and(|a| a.start < i) {
                    opaque += 1;
                }
                let found = [self.atoms.get(atom), self.opaque.get(opaque)]
                    .into_iter()
                    .flatten()
                    .find(|a| a.start == i)
                    .copied();
                if let Some(found) = found {
                    emit_text(line, text, i, offset, sink);
                    self.emit_atom(line, found, offset, sink);
                    i = found.end;
                    text = i;
                    continue;
                }
            } else if matches!(byte, b'*' | b'/' | b'_' | b'-') {
                let bit = 1u8 << (mark_index(byte).unwrap_or(3) - 3);
                if active & bit == 0
                    && let Some(close) = self.mark_end(line, i, end)
                {
                    emit_text(line, text, i, offset, sink);
                    let mark = match byte {
                        b'*' => Mark::Bold,
                        b'/' => Mark::Italic,
                        b'_' => Mark::Underline,
                        _ => Mark::Strikethrough,
                    };
                    sink.start_mark(mark, offset + i);
                    self.emit_marks(line, i + 2, close - 2, offset, active | bit, sink);
                    sink.end_mark(mark, offset + close);
                    i = close;
                    text = i;
                    continue;
                }
            }
            i += 1;
        }
        emit_text(line, text, end, offset, sink);
    }

    fn emit_atom<'a>(
        &self,
        line: &'a str,
        atom: Atom,
        offset: usize,
        sink: &mut impl InlineSink<'a>,
    ) {
        let Atom { start, end, kind } = atom;
        let span = Span::new(offset + start, offset + end);
        match kind {
            AtomKind::Leaf(leaf) => {
                let content = match leaf {
                    Leaf::Macro => &line[start + 2..end],
                    Leaf::Image => &line[start + 1..end - 1],
                    _ => &line[start + 2..end - 2],
                };
                sink.leaf(leaf, content, span);
            }
            AtomKind::BareLink => {
                let url = &line[start..end];
                sink.start_link(url, true, span.start);
                sink.text(url, span);
                sink.end_link(span.end);
            }
            AtomKind::Link { label, url } => {
                sink.start_link(&line[url.0..url.1], false, span.start);
                self.emit_label(line, label, offset, sink);
                sink.end_link(span.end);
            }
        }
    }

    /// Labels have no marks other than the opaque ones, but the whole label can be an image.
    fn emit_label<'a>(
        &self,
        line: &'a str,
        (start, end): (usize, usize),
        offset: usize,
        sink: &mut impl InlineSink<'a>,
    ) {
        if is_image(&line[start..end]) {
            let span = Span::new(offset + start, offset + end);
            sink.leaf(Leaf::Image, &line[start + 1..end - 1], span);
            return;
        }
        let end = start + line[start..end].trim_end().len();
        let first = self.opaque.partition_point(|a| a.start < start);
        let mut text = start;
        for atom in &self.opaque[first..] {
            if atom.start >= end {
                break;
            }
            emit_text(line, text, atom.start, offset, sink);
            self.emit_atom(line, *atom, offset, sink);
            text = atom.end;
        }
        emit_text(line, text, end, offset, sink);
    }
}

fn emit_text<'a>(
    line: &'a str,
    start: usize,
    end: usize,
    offset: usize,
    sink: &mut impl InlineSink<'a>,
) {
    if start < end {
        sink.text(&line[start..end], Span::new(offset + start, offset + end));
    }
}

/// Cheap test that is only false when the line certainly has no opaque construct, link or image.
fn may_have_markup(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.iter().enumerate().any(|(i, &b)| match b {
        b'[' | b'@' => true,
        b'`' | b'"' | b'\'' | b'%' => bytes.get(i + 1) == Some(&b),
        b':' => bytes[i + 1..].starts_with(b"//"),
        b'w' | b'W' => starts_with_ignore_case(&bytes[i..], "www"),
        b'f' | b'F' => starts_with_ignore_case(&bytes[i..], "ftp."),
        _ => false,
    })
}

fn find_byte(bytes: &[u8], from: usize, byte: u8) -> Option<usize> {
    let rest = bytes.get(from..)?;
    rest.iter().position(|&b| b == byte).map(|p| from + p)
}

fn starts_with_ignore_case(bytes: &[u8], prefix: &str) -> bool {
    bytes
        .get(..prefix.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn blank_at(line: &str, at: usize) -> bool {
    line[at..].starts_with(char::is_whitespace)
}

fn blank_before(line: &str, at: usize) -> bool {
    line[..at].ends_with(char::is_whitespace)
}

pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_boundary(line: &str, masked: &[u8], at: usize) -> bool {
    let before = at > 0
        && masked[at - 1] != HIDDEN
        && line[..at].chars().next_back().is_some_and(is_word_char);
    let after = masked.get(at).is_some_and(|&b| b != HIDDEN)
        && line[at..].chars().next().is_some_and(is_word_char);
    before != after
}

pub(crate) fn is_url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"%._/~:,=$@&+-".contains(&b)
}

fn is_form_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"/%&=+:;.,$@*_-".contains(&b)
}

fn is_anchor_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"%._-".contains(&b)
}

pub(crate) fn is_user_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.-".contains(&b)
}

fn form_end(bytes: &[u8], at: usize) -> usize {
    if bytes.get(at) != Some(&b'?') {
        return at;
    }
    let form = bytes[at + 1..]
        .iter()
        .take_while(|&&b| is_form_char(b))
        .count();
    if form == 0 { at } else { at + 1 + form }
}

/// `([A-Za-z0-9_-]+\.)+[A-Za-z]{2,4}\b`, longest match.
fn domain_end(line: &str, bytes: &[u8], at: usize) -> Option<usize> {
    let mut best = None;
    let mut label = at;
    loop {
        let mut end = label;
        while bytes
            .get(end)
            .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            end += 1;
        }
        if end == label {
            return best;
        }
        if label > at {
            let letters = bytes[label..end]
                .iter()
                .take_while(|b| b.is_ascii_alphabetic())
                .count();
            let stop = label + letters;
            if (2..=4).contains(&letters) && !line[stop..].starts_with(is_word_char) {
                best = Some(stop);
            }
        }
        if bytes.get(end) != Some(&b'.') {
            return best;
        }
        label = end + 1;
    }
}

/// If `[path.ext]` starts at `at`, return where it ends.
fn image_end(line: &str, masked: &[u8], at: usize) -> Option<usize> {
    let path = &line[at + 1..];
    let len = path
        .char_indices()
        .find(|&(i, c)| {
            masked[at + 1 + i] == HIDDEN || !(c.is_alphanumeric() || "_,.+%$#@!?~/-".contains(c))
        })
        .map(|(i, _)| i)?;
    (path.as_bytes()[len] == b']' && has_image_extension(&path[..len])).then_some(at + len + 2)
}

fn has_image_extension(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(name, ext)| {
        !name.is_empty()
            && ["png", "jpg", "jpeg", "gif", "eps", "bmp", "svg"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

fn is_image(text: &str) -> bool {
    text.starts_with('[') && image_end(text, text.as_bytes(), 0) == Some(text.len())
}

/// If a macro starts at `at`, return where its name ends.
fn macro_name_end(line: &str, at: usize) -> Option<usize> {
    let rest = line.as_bytes()[at..].strip_prefix(b"%%")?;
    MACROS
        .iter()
        .filter(|name| starts_with_ignore_case(rest, name))
        .map(|name| at + 2 + name.len())
        .find(|&end| !line[end..].starts_with(is_word_char))
}

// ── Questions the writer asks ────────────────────────────────────────────────────

/// Whether `text` as a whole is a macro.
pub(crate) fn is_macro(text: &str) -> bool {
    macro_name_end(text, 0).is_some_and(|end| match text[end..].strip_prefix('(') {
        Some(format) => format.find(')') == Some(format.len() - 1),
        None => end == text.len(),
    })
}

/// Whether there is a macro anywhere in `line`.
pub(crate) fn has_macro(line: &str) -> bool {
    line.match_indices("%%")
        .any(|(at, _)| macro_name_end(line, at).is_some())
}

pub(crate) fn starts_with_macro(line: &str) -> bool {
    macro_name_end(line, 0).is_some()
}

/// Whether `[path]` is an image.
pub(crate) fn is_image_path(path: &str) -> bool {
    is_image(&format!("[{path}]"))
}

/// Whether `url` can be the address in `[label address]`.
pub(crate) fn is_link_target(url: &str) -> bool {
    let mut parser = InlineParser {
        masked: url.as_bytes().to_vec(),
        ..Default::default()
    };
    parser.is_target(url, 0, url.len())
}

/// Whether `text` starts with a plain address of `len` bytes that the rest doesn't extend or
/// shorten.
pub(crate) fn is_address(text: &str, len: usize) -> bool {
    let mut parser = InlineParser {
        masked: text.as_bytes().to_vec(),
        ..Default::default()
    };
    word_boundary(text, text.as_bytes(), 0) && parser.address_end(text, 0, text.len()) == Some(len)
}

/// Whether `text` is read as plain text where the marks in `active` are open.
///
/// `around` says whether a `_` touches the text before and after it. That is part of a word, so it
/// decides where addresses and macros start and end.
pub(crate) fn is_plain(text: &str, active: &[&str], around: (bool, bool)) -> bool {
    let bytes = text.as_bytes();
    let has_mark = bytes
        .windows(2)
        .any(|w| w[0] == w[1] && matches!(w[0], b'*' | b'/' | b'_' | b'-'));
    if !has_mark && !may_have_markup(text) {
        return true;
    }
    let mut parser = InlineParser::default();
    let underscore = |touches| if touches { "_" } else { "" };
    parser.scan(&[underscore(around.0), text, underscore(around.1)].concat());
    if !parser.opaque.is_empty() || !parser.atoms.is_empty() {
        return false;
    }
    parser.scan(text);
    // Addresses found only without the `_` are text.
    parser.masked.copy_from_slice(bytes);
    parser.next_close = Default::default();
    let active_mark = |b: u8| active.iter().any(|m| m.as_bytes()[0] == b);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let b = bytes[i];
        if matches!(b, b'*' | b'/' | b'_' | b'-') && bytes[i + 1] == b {
            if !active_mark(b) {
                if parser.mark_end(text, i, bytes.len()).is_some() {
                    return false;
                }
            } else if i > 0 && !blank_before(text, i) {
                // Closes the open mark, unless only more mark characters follow: those join the
                // contents.
                let run = bytes[i..].iter().take_while(|&&c| c == b).count();
                if i + run < bytes.len() {
                    return false;
                }
                break;
            }
        }
        i += 1;
    }
    true
}

/// Whether `text` is read as plain text in the label of a link.
pub(crate) fn is_plain_label(text: &str) -> bool {
    if text.contains(']') {
        return false;
    }
    let mut parser = InlineParser::default();
    parser.scan(text);
    parser.opaque.is_empty()
}

/// Whether `content` can be written between two `mark`s and come back unchanged.
pub(crate) fn fits_marks(content: &str, mark: &str) -> bool {
    let line = format!("{mark}{content}{mark}");
    let mut parser = InlineParser {
        masked: line.as_bytes().to_vec(),
        ..Default::default()
    };
    parser.mark_end(&line, 0, line.len()) == Some(line.len())
}

/// Whether `url` is an e-mail address, with or without form data.
#[cfg(feature = "rescribe")]
pub(crate) fn is_email(url: &str) -> bool {
    let mut parser = InlineParser {
        masked: url.as_bytes().to_vec(),
        ..Default::default()
    };
    parser.email_end(url, 0, url.len()) == Some(url.len())
}
