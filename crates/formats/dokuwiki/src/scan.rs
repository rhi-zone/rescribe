//! Token recognition: which construct, if any, starts at a position, and where it ends.
//!
//! The rules follow DokuWiki's `inc/Parsing/ParserMode` patterns and the closer check in
//! `inc/Parsing/Lexer`: a formatting delimiter opens only if its closer follows before the next
//! blank line and before the closer of the enclosing format. Openers without a closer are text.

use std::borrow::Cow;

use crate::ast::{Inline, Span};

/// The window ended before the scanner could decide. Only possible when more input may follow.
#[derive(Debug)]
pub(crate) struct More;

pub(crate) type R<T> = Result<T, More>;

/// Default `conf/entities.conf`, in its order: the first match wins.
pub(crate) const ENTITIES: &[(&str, &str)] = &[
    ("<->", "\u{2194}"),
    ("->", "\u{2192}"),
    ("<-", "\u{2190}"),
    ("<=>", "\u{21d4}"),
    ("=>", "\u{21d2}"),
    ("<=", "\u{21d0}"),
    (">>", "\u{bb}"),
    ("<<", "\u{ab}"),
    ("---", "\u{2014}"),
    ("--", "\u{2013}"),
    ("(c)", "\u{a9}"),
    ("(tm)", "\u{2122}"),
    ("(r)", "\u{ae}"),
    ("...", "\u{2026}"),
];

/// Default `conf/smileys.conf`.
const SMILEYS: &[&str] = &[
    "8-)", "8-O", "8-o", ":-(", ":-)", "=)", ":-/", ":-\\", ":-?", ":-D", ":-P", ":-o", ":-O",
    ":-x", ":-X", ":-|", ";-)", "m(", "^_^", ":?:", ":!:", "LOL", "FIXME", "DELETEME",
];

/// Default `conf/scheme.conf`, plus `file`, which DokuWiki links with a separate pattern.
const SCHEMES: &[&str] = &[
    "https", "http", "telnet", "gopher", "wais", "ftp", "ed2k", "irc", "ldap", "file",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Bold,
    Italic,
    Underline,
    Code,
    Subscript,
    Superscript,
    Strikethrough,
    Footnote,
}

const MODES: usize = 8;

impl Mode {
    /// Whether both delimiters are the same doubled character.
    pub(crate) fn is_symmetric(self) -> bool {
        matches!(
            self,
            Mode::Bold | Mode::Italic | Mode::Underline | Mode::Code
        )
    }

    pub(crate) fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            Mode::Bold => ("**", "**"),
            Mode::Italic => ("//", "//"),
            Mode::Underline => ("__", "__"),
            Mode::Code => ("''", "''"),
            Mode::Subscript => ("<sub>", "</sub>"),
            Mode::Superscript => ("<sup>", "</sup>"),
            Mode::Strikethrough => ("<del>", "</del>"),
            Mode::Footnote => ("((", "))"),
        }
    }
}

/// A construct consumed in one step. Its parts are at fixed offsets from its two ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Atom {
    LineBreak,
    Entity,
    Smiley,
    Macro,
    Percent,
    NowikiTag,
    Link,
    Bare,
    Email,
    Media,
    Code,
    File,
    RawInline(&'static str),
    RawBlock(&'static str),
}

impl Atom {
    pub(crate) fn is_block(self) -> bool {
        matches!(self, Atom::Code | Atom::File | Atom::RawBlock(_))
    }
}

#[derive(Clone, Copy)]
enum Needle {
    Brackets,
    Braces,
    Percents,
    Nowiki,
    Code,
    File,
    HtmlInline,
    PhpInline,
    HtmlBlock,
    PhpBlock,
}

const NEEDLES: [&str; 10] = [
    "]]",
    "}}",
    "%%",
    "</nowiki>",
    "</code>",
    "</file>",
    "</html>",
    "</php>",
    "</HTML>",
    "</PHP>",
];

/// The last search result: from anywhere in `from..=at`, the next occurrence is `at`.
#[derive(Clone, Copy, Default)]
struct Found {
    from: usize,
    at: usize,
    valid: bool,
    /// Nothing occurs at or after this position.
    none_from: Option<usize>,
}

/// Closer search memo. It makes the search linear overall: each mode scans each byte about once.
#[derive(Clone, Copy, Default)]
struct Closer {
    from: usize,
    at: usize,
    valid: bool,
    fail_from: usize,
    fail_until: usize,
}

pub(crate) struct Scanner<'a> {
    pub(crate) src: &'a [u8],
    /// Whether `src` ends where the document ends.
    pub(crate) eof: bool,
    /// Whether lines starting with `>` are quotes. A footnote's closer isn't searched in them.
    pub(crate) quote_lines: bool,
    found: [Found; NEEDLES.len()],
    closers: [Closer; MODES],
}

pub(crate) fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

pub(crate) fn is_url_punct(c: u8) -> bool {
    matches!(c, b'.' | b':' | b'?' | b'-' | b';' | b',')
}

fn is_url_char(c: u8) -> bool {
    is_word(c)
        || is_url_punct(c)
        || matches!(
            c,
            b'/' | b'#' | b'~' | b'+' | b'=' | b'&' | b'%' | b'@' | b'!' | b'[' | b']'
        )
}

fn is_email_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~.-".contains(&c)
}

impl<'a> Scanner<'a> {
    pub(crate) fn new(src: &'a [u8], eof: bool) -> Self {
        Scanner {
            src,
            eof,
            quote_lines: true,
            found: Default::default(),
            closers: Default::default(),
        }
    }

    /// The byte at `i`, or `None` at the end of the document.
    pub(crate) fn at(&self, i: usize) -> R<Option<u8>> {
        match self.src.get(i) {
            Some(&c) => Ok(Some(c)),
            None if self.eof => Ok(None),
            None => Err(More),
        }
    }

    /// The length of the line end at `i`: 0 at the end of the document.
    pub(crate) fn newline(&self, i: usize) -> R<Option<usize>> {
        Ok(match self.at(i)? {
            None => Some(0),
            Some(b'\n') => Some(1),
            Some(b'\r') if self.at(i + 1)? == Some(b'\n') => Some(2),
            Some(_) => None,
        })
    }

    /// The first position at or after `i` that isn't a space or tab.
    pub(crate) fn skip_blanks(&self, mut i: usize) -> R<usize> {
        while self.at(i)?.is_some_and(is_blank) {
            i += 1;
        }
        Ok(i)
    }

    /// The position of the line end at or after `i`, and its length.
    pub(crate) fn line_end(&self, mut i: usize) -> R<(usize, usize)> {
        loop {
            if let Some(len) = self.newline(i)? {
                return Ok((i, len));
            }
            i += 1;
        }
    }

    pub(crate) fn starts_with(&self, i: usize, literal: &str) -> R<bool> {
        for (k, want) in literal.bytes().enumerate() {
            if self.at(i + k)? != Some(want) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn starts_with_ignore_case(&self, i: usize, literal: &str) -> R<bool> {
        for (k, want) in literal.bytes().enumerate() {
            if !self
                .at(i + k)?
                .is_some_and(|c| c.eq_ignore_ascii_case(&want))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn previous(&self, i: usize) -> Option<u8> {
        i.checked_sub(1).map(|p| self.src[p])
    }

    /// The first occurrence of `needle` at or after `from`.
    fn find(&mut self, needle: Needle, from: usize) -> R<Option<usize>> {
        let memo = &mut self.found[needle as usize];
        if memo.none_from.is_some_and(|none| none <= from) {
            return Ok(None);
        }
        if memo.valid && memo.from <= from && from <= memo.at {
            return Ok(Some(memo.at));
        }
        let pattern = NEEDLES[needle as usize].as_bytes();
        let mut i = from;
        while let Some(offset) = self
            .src
            .get(i..)
            .and_then(|rest| rest.iter().position(|&c| c == pattern[0]))
        {
            i += offset;
            if self.src[i..].starts_with(pattern) {
                memo.from = from;
                memo.at = i;
                memo.valid = true;
                return Ok(Some(i));
            }
            i += 1;
        }
        if !self.eof {
            return Err(More);
        }
        memo.none_from = Some(from);
        Ok(None)
    }

    /// The format whose opening delimiter is at `i`.
    pub(crate) fn opener(&self, i: usize) -> R<Option<Mode>> {
        let mode = match self.src[i] {
            b'*' => Mode::Bold,
            b'/' => Mode::Italic,
            b'_' => Mode::Underline,
            b'\'' => Mode::Code,
            b'(' => Mode::Footnote,
            b'<' => {
                for mode in [Mode::Subscript, Mode::Superscript, Mode::Strikethrough] {
                    if self.starts_with(i, mode.delimiters().0)?
                        && self.at(i + 5)?.is_some_and(|c| !is_space(c))
                    {
                        return Ok(Some(mode));
                    }
                }
                return Ok(None);
            }
            _ => return Ok(None),
        };
        if !self.starts_with(i, mode.delimiters().0)? {
            return Ok(None);
        }
        if mode == Mode::Footnote {
            return Ok(Some(mode));
        }
        let next = self.at(i + 2)?;
        Ok(next
            .is_some_and(|c| !is_space(c) && c != self.src[i])
            .then_some(mode))
    }

    /// Where the closer of `mode` starts, for content starting at `from`.
    pub(crate) fn closer(&mut self, mode: Mode, from: usize) -> R<Option<usize>> {
        let memo = self.closers[mode as usize];
        if memo.valid && memo.from <= from && from <= memo.at {
            return Ok(Some(memo.at));
        }
        if memo.fail_from <= from && from < memo.fail_until {
            return Ok(None);
        }
        let close = mode.delimiters().1;
        let footnote = mode == Mode::Footnote;
        let mut i = from;
        let fail_until = loop {
            let Some(c) = self.at(i)? else {
                break usize::MAX;
            };
            if footnote
                && self.quote_lines
                && let Some(len @ 1..) = self.newline(i)?
                && self.at(i + len)? == Some(b'>')
            {
                (i, _) = self.line_end(i + len)?;
                continue;
            }
            if !footnote && let Some(len) = self.newline(i)? {
                let next = self.skip_blanks(i + len)?;
                if self.newline(next)?.is_some() {
                    break i + 1;
                }
            }
            if c == close.as_bytes()[0]
                && self.starts_with(i, close)?
                && (footnote || self.previous(i).is_some_and(|c| !is_space(c)))
            {
                let memo = &mut self.closers[mode as usize];
                (memo.from, memo.at, memo.valid) = (from, i, true);
                return Ok(Some(i));
            }
            i = match self.atom(i, footnote)? {
                Some((_, end)) => end,
                None => i + 1,
            };
        };
        let memo = &mut self.closers[mode as usize];
        (memo.fail_from, memo.fail_until) = (from, fail_until);
        Ok(None)
    }

    /// The atom at `i` and its end. `protected` says whether code and raw blocks are allowed:
    /// they aren't inside text formatting.
    pub(crate) fn atom(&mut self, i: usize, protected: bool) -> R<Option<(Atom, usize)>> {
        let c = self.src[i];
        let after_word = self.previous(i).is_some_and(is_word);
        if is_word(c) {
            if after_word {
                return Ok(None);
            }
            if c.is_ascii_digit()
                && let Some(end) = self.dimensions(i)?
            {
                return Ok(Some((Atom::Entity, end)));
            }
            if let Some(end) = self.smiley(i)? {
                return Ok(Some((Atom::Smiley, end)));
            }
            return Ok(self.bare_url(i)?.map(|end| (Atom::Bare, end)));
        }
        match c {
            b'\\' if self.at(i + 1)? == Some(b'\\') => {
                if self.at(i + 2)?.is_some_and(is_blank) {
                    return Ok(Some((Atom::LineBreak, i + 3)));
                }
                if self.newline(i + 2)?.is_some() {
                    return Ok(Some((Atom::LineBreak, i + 2)));
                }
                return Ok(self.windows_share(i)?.map(|end| (Atom::Bare, end)));
            }
            b'[' if self.at(i + 1)? == Some(b'[') => {
                let Some(mut close) = self.find(Needle::Brackets, i + 2)? else {
                    return Ok(None);
                };
                while self.at(close + 2)? == Some(b']') {
                    close += 1;
                }
                return Ok(Some((Atom::Link, close + 2)));
            }
            b'{' if self.at(i + 1)? == Some(b'{') => {
                return Ok(self
                    .find(Needle::Braces, i + 2)?
                    .filter(|&close| close > i + 2)
                    .map(|close| (Atom::Media, close + 2)));
            }
            b'%' if self.at(i + 1)? == Some(b'%') => {
                return Ok(self
                    .find(Needle::Percents, i + 2)?
                    .map(|close| (Atom::Percent, close + 2)));
            }
            b'~' => return Ok(self.control_macro(i)?.map(|end| (Atom::Macro, end))),
            b'<' => {
                if let Some(found) = self.tag(i, protected)? {
                    return Ok(Some(found));
                }
            }
            _ => {}
        }
        if let Some(end) = self.smiley(i)? {
            return Ok(Some((Atom::Smiley, end)));
        }
        if matches!(c, b'<' | b'-' | b'=' | b'>' | b'(' | b'.') {
            for (from, _) in ENTITIES {
                if from.as_bytes()[0] == c && self.starts_with(i, from)? {
                    return Ok(Some((Atom::Entity, i + from.len())));
                }
            }
        }
        Ok(None)
    }

    fn tag(&mut self, i: usize, protected: bool) -> R<Option<(Atom, usize)>> {
        if self.starts_with(i, "<nowiki>")? {
            return Ok(self
                .find(Needle::Nowiki, i + 8)?
                .map(|close| (Atom::NowikiTag, close + 9)));
        }
        if protected {
            for (open, atom, needle) in [
                ("<code", Atom::Code, Needle::Code),
                ("<file", Atom::File, Needle::File),
            ] {
                if self.starts_with(i, open)? && !self.at(i + 5)?.is_some_and(is_word) {
                    return Ok(self.find(needle, i + 5)?.map(|close| (atom, close + 7)));
                }
            }
            for (open, atom, needle) in [
                ("<html>", Atom::RawInline("html"), Needle::HtmlInline),
                ("<php>", Atom::RawInline("php"), Needle::PhpInline),
                ("<HTML>", Atom::RawBlock("html"), Needle::HtmlBlock),
                ("<PHP>", Atom::RawBlock("php"), Needle::PhpBlock),
            ] {
                if self.starts_with(i, open)? {
                    return Ok(self
                        .find(needle, i + open.len())?
                        .map(|close| (atom, close + open.len() + 1)));
                }
            }
        }
        Ok(self.email(i)?.map(|end| (Atom::Email, end)))
    }

    fn email(&self, i: usize) -> R<Option<usize>> {
        let mut at = i + 1;
        while self.at(at)?.is_some_and(is_email_char) {
            at += 1;
        }
        if at == i + 1 || self.at(at)? != Some(b'@') {
            return Ok(None);
        }
        let mut end = at + 1;
        while self
            .at(end)?
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
        {
            end += 1;
        }
        if self.at(end)? != Some(b'>') {
            return Ok(None);
        }
        let labels: Vec<&[u8]> = self.src[at + 1..end].split(|&c| c == b'.').collect();
        let valid = labels.len() >= 2
            && labels
                .iter()
                .all(|l| !l.is_empty() && !l.starts_with(b"-") && !l.ends_with(b"-"))
            && labels
                .last()
                .is_some_and(|l| l.len() >= 2 && l[0].is_ascii_alphabetic());
        Ok(valid.then_some(end + 1))
    }

    fn control_macro(&self, i: usize) -> R<Option<usize>> {
        for literal in ["~~NOTOC~~", "~~NOCACHE~~"] {
            if self.starts_with(i, literal)? {
                return Ok(Some(i + literal.len()));
            }
        }
        if !self.starts_with(i, "~~INFO:")? {
            return Ok(None);
        }
        let mut end = i + 7;
        while self.at(end)?.is_some_and(is_word) {
            end += 1;
        }
        Ok((end > i + 7 && self.starts_with(end, "~~")?).then_some(end + 2))
    }

    fn smiley(&self, i: usize) -> R<Option<usize>> {
        if self.previous(i).is_some_and(is_word) {
            return Ok(None);
        }
        for smiley in SMILEYS {
            if smiley.as_bytes()[0] == self.src[i]
                && self.starts_with(i, smiley)?
                && !self.at(i + smiley.len())?.is_some_and(is_word)
            {
                return Ok(Some(i + smiley.len()));
            }
        }
        Ok(None)
    }

    /// `640x480`.
    fn dimensions(&self, i: usize) -> R<Option<usize>> {
        let digits = |mut j: usize| -> R<usize> {
            while self.at(j)?.is_some_and(|c| c.is_ascii_digit()) {
                j += 1;
            }
            Ok(j)
        };
        let x = digits(i)?;
        if (x == i + 1 && self.src[i] == b'0') || !matches!(self.at(x)?, Some(b'x' | b'X')) {
            return Ok(None);
        }
        let end = digits(x + 1)?;
        Ok((end > x + 1 && !self.at(end)?.is_some_and(is_word)).then_some(end))
    }

    /// `\\server\share`.
    fn windows_share(&self, i: usize) -> R<Option<usize>> {
        let mut end = i + 2;
        while self.at(end)?.is_some_and(is_word) {
            end += 1;
        }
        if end == i + 2 {
            return Ok(None);
        }
        let host = end;
        while self.at(end)? == Some(b'\\') {
            let mut next = end + 1;
            while self
                .at(next)?
                .is_some_and(|c| is_word(c) || c == b'-' || c == b'$')
            {
                next += 1;
            }
            if next == end + 1 {
                break;
            }
            end = next;
        }
        Ok((end > host).then_some(end))
    }

    fn bare_url(&self, i: usize) -> R<Option<usize>> {
        for scheme in SCHEMES {
            let rest = i + scheme.len();
            if self.src[i].eq_ignore_ascii_case(&scheme.as_bytes()[0])
                && self.starts_with_ignore_case(i, scheme)?
                && self.starts_with(rest, "://")?
            {
                return self.url_end(rest + 3, rest + 4);
            }
        }
        if matches!(self.previous(i), Some(b'/' | b'\\')) {
            return Ok(None);
        }
        for prefix in ["www.", "ww.", "ftp.", "ft."] {
            if !self.starts_with_ignore_case(i, prefix)? {
                continue;
            }
            let host = i + prefix.len();
            let mut dot = host;
            while self.at(dot)?.is_some_and(|c| is_word(c) || is_url_punct(c)) {
                if dot > host && self.src[dot] == b'.' {
                    let next = self.at(dot + 1)?;
                    if next.is_some_and(|c| is_word(c) || is_url_punct(c)) {
                        return self.url_end(host, dot + 3);
                    }
                    break;
                }
                dot += 1;
            }
            return Ok(None);
        }
        Ok(None)
    }

    /// The end of the URL characters from `from`, without trailing punctuation, but not
    /// before `min`.
    fn url_end(&self, from: usize, min: usize) -> R<Option<usize>> {
        let mut run = from;
        while self.at(run)?.is_some_and(is_url_char) {
            run += 1;
        }
        let mut end = run;
        while end > min && is_url_punct(self.src[end - 1]) {
            end -= 1;
        }
        Ok((run >= min).then_some(end))
    }
}

/// Whether `source` is read as one `atom`.
pub(crate) fn is_atom(source: &str, atom: Atom) -> bool {
    let mut scanner = Scanner::new(source.as_bytes(), true);
    !source.is_empty()
        && matches!(scanner.atom(0, true), Ok(Some((found, end))) if found == atom && end == source.len())
}

/// Whether writing `head` right after `tail` changes how either is read.
///
/// The first byte of `tail` is what precedes the part to check. If `token` is more than 1,
/// `tail[1..token]` is an atom. `whole` says that `head` is an atom, rather than a delimiter or
/// text.
pub(crate) fn joins(tail: &str, token: usize, head: &str, whole: bool) -> bool {
    let source = [tail, head].concat();
    let mut scanner = Scanner::new(source.as_bytes(), true);
    let mut end_of = |i| match scanner.atom(i, true) {
        Ok(Some((_, end))) => Some(end),
        _ => None,
    };
    let mut i = 1;
    if token > 1 {
        if end_of(1) != Some(token) {
            return true;
        }
        i = token;
    }
    while i < tail.len() {
        i = end_of(i).unwrap_or(i + 1);
    }
    i > tail.len() || (whole && end_of(i) != Some(source.len()))
}

/// Source bytes as text. Invalid UTF-8 becomes U+FFFD.
pub(crate) fn text(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

/// Like [`text`], with line ends normalized to `\n`.
pub(crate) fn verbatim(bytes: &[u8]) -> Cow<'_, str> {
    let text = text(bytes);
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        text
    }
}

/// See [`Inline::literal`].
pub(crate) fn literal(source: &str, in_table: bool) -> Vec<Inline> {
    let bytes = source.as_bytes();
    let mut scanner = Scanner::new(bytes, true);
    // A `%` next to a `%%` delimiter would move it.
    let tag = source.contains('%');
    let mut out = Vec::new();
    let mut plain = 0;
    let mut i = 0;
    while i < bytes.len() {
        let end = special_end(&mut scanner, i, in_table);
        if end == i {
            i += 1;
            continue;
        }
        if plain < i {
            out.push(Inline::Text(source[plain..i].to_string(), Span::NONE));
        }
        push_nowiki(&mut out, &source[i..end], tag);
        i = end;
        plain = end;
    }
    if plain < bytes.len() {
        out.push(Inline::Text(source[plain..].to_string(), Span::NONE));
    }
    out
}

/// The end of the markup at `i` that has to be protected, or `i` if there is none. A delimiter
/// counts even if nothing closes it here, since a later node might.
fn special_end(scanner: &mut Scanner<'_>, i: usize, in_table: bool) -> usize {
    let rest = &scanner.src[i..];
    let c = rest[0];
    if b"*/_'%[{(\\~".contains(&c) && rest.get(1) == Some(&c) {
        return i + rest.iter().take_while(|&&next| next == c).count();
    }
    if in_table && matches!(c, b'|' | b'^') {
        return i + 1;
    }
    if c == b'<'
        && rest
            .get(1)
            .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'/')
    {
        return i + 1;
    }
    match scanner.atom(i, true) {
        Ok(Some((_, end))) => end,
        _ => i,
    }
}

fn push_nowiki(out: &mut Vec<Inline>, content: &str, tag: bool) {
    const CLOSE: &str = "</nowiki>";
    if !tag {
        out.push(Inline::Nowiki {
            content: content.to_string(),
            tag: false,
            span: Span::NONE,
        });
        return;
    }
    // No quoting form holds its own closer, so it is split across two spans.
    let mut rest = content;
    while let Some(at) = rest.find(CLOSE) {
        let (head, tail) = rest.split_at(at + 1);
        push_nowiki_tag(out, head);
        rest = tail;
    }
    push_nowiki_tag(out, rest);
}

fn push_nowiki_tag(out: &mut Vec<Inline>, content: &str) {
    out.push(Inline::Nowiki {
        content: content.to_string(),
        tag: true,
        span: Span::NONE,
    });
}
