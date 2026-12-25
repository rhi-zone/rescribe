//! The inline parser.
//!
//! reStructuredText has no nested inline markup: a start-string is closed by
//! the first valid end-string, and everything between them is text. One forward
//! scan therefore suffices. A search for an end-string that fails is remembered
//! per delimiter ([`Inlines::unclosed`]), because no later start-string of that
//! kind can be closed either; this keeps the scan linear.

use crate::ast::{DirectiveHead, LinkKind, RefKind};
use crate::sink::{Sink, TagEnd};
use rescribe_format_api::{Diagnostic, Severity, Span};
use std::borrow::Cow;
use std::collections::HashMap;

// ── Character classes, shared with the writer ───────────────────────────────

/// Unicode punctuation (Ps, Pi, Pf, Pe, Pd, Po) in the blocks where it is
/// common; docutils accepts it on both sides of inline markup.
fn is_wide_punctuation(c: char) -> bool {
    matches!(c,
        '\u{a1}' | '\u{a7}' | '\u{ab}' | '\u{b6}' | '\u{b7}' | '\u{bb}' | '\u{bf}'
        | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}'
        | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301f}'
        | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff1f}' | '\u{ff3b}' | '\u{ff3d}'
        | '\u{ff5b}' | '\u{ff5d}')
}

/// Whether inline markup may start after `prev`.
pub(crate) fn can_start_after(prev: Option<char>) -> bool {
    prev.is_none_or(|c| {
        c.is_whitespace() || "-:/'\"<([{".contains(c) || (!c.is_ascii() && is_wide_punctuation(c))
    })
}

/// Whether inline markup may end before `next`.
pub(crate) fn can_end_before(next: Option<char>) -> bool {
    next.is_none_or(|c| {
        c.is_whitespace()
            || "'\")]}>-/\\:.,;!?".contains(c)
            || (!c.is_ascii() && is_wide_punctuation(c))
    })
}

/// The closing character that, right after a start-string preceded by `open`,
/// makes that start-string literal (`"*"`).
pub(crate) fn matching_quote(open: Option<char>) -> Option<char> {
    Some(match open? {
        c @ ('\'' | '"') => c,
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        '\u{2018}' => '\u{2019}',
        '\u{201c}' => '\u{201d}',
        '\u{ab}' => '\u{bb}',
        _ => return None,
    })
}

const SCHEMES: &[&str] = &[
    "aim",
    "callto",
    "cid",
    "data",
    "dns",
    "feed",
    "file",
    "ftp",
    "geo",
    "git",
    "go",
    "gopher",
    "h323",
    "http",
    "https",
    "im",
    "imap",
    "irc",
    "ircs",
    "ldap",
    "ldaps",
    "magnet",
    "mailto",
    "mid",
    "nfs",
    "news",
    "nntp",
    "rsync",
    "rtsp",
    "service",
    "sftp",
    "sip",
    "sips",
    "sms",
    "snmp",
    "ssh",
    "steam",
    "svn",
    "tag",
    "tel",
    "telnet",
    "tftp",
    "urn",
    "view-source",
    "wais",
    "ws",
    "wss",
    "xmpp",
];

pub(crate) fn is_scheme(s: &str) -> bool {
    s.len() <= 11 && SCHEMES.iter().any(|k| k.eq_ignore_ascii_case(s))
}

fn char_at(s: &str, pos: usize) -> Option<char> {
    s[pos..].chars().next()
}

fn char_before(s: &str, pos: usize) -> Option<char> {
    s[..pos].chars().next_back()
}

/// Length of the simple reference name at the start of `s`: alphanumeric runs
/// joined by single `-_.+:` characters.
pub(crate) fn simple_name(s: &str) -> usize {
    let mut end = 0;
    let mut joiner = false;
    for (i, c) in s.char_indices() {
        if c.is_alphanumeric() {
            end = i + c.len_utf8();
            joiner = false;
        } else if end > 0 && !joiner && "-_.+:".contains(c) {
            joiner = true;
        } else {
            break;
        }
    }
    end
}

/// Resolve backslash escapes: `\x` is `x`, and an escaped space is nothing.
pub(crate) fn unescape(s: Cow<'_, str>) -> Cow<'_, str> {
    if !s.contains('\\') {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
        } else if let Some(c) = chars.next().filter(|c| !c.is_whitespace()) {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// Decode a link destination: whitespace is dropped unless escaped.
pub(crate) fn unescape_url(s: Cow<'_, str>) -> Cow<'_, str> {
    if !s.contains(|c: char| c == '\\' || c.is_whitespace()) {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.extend(
                chars
                    .next()
                    .map(|c| if c.is_whitespace() { ' ' } else { c }),
            );
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// Whether `s` ends with an underscore that is not escaped.
fn ends_as_reference(s: &str) -> bool {
    s.strip_suffix('_')
        .is_some_and(|rest| !rest.is_empty() && !ends_escaping(rest))
}

/// Whether the last character of `s` is a backslash that escapes what follows.
fn ends_escaping(s: &str) -> bool {
    s.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// Whether `s` starts like an absolute URI or is an email address. Such a
/// destination is never an alias, even if it ends with an underscore.
fn is_uri(s: &str) -> bool {
    let scheme = s
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || b".+-".contains(b))
        .count();
    let after = |i: usize| s[i..].chars().next().is_some_and(|c| !c.is_whitespace());
    let absolute = s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s[scheme..].starts_with(':')
        && after(scheme + 1);
    absolute
        || s.split_once('@').is_some_and(|(local, host)| {
            !local.is_empty() && !host.is_empty() && !s.contains(char::is_whitespace)
        })
}

/// The name in the body of an indirect target: `name_` or `` `some name`_ ``.
pub(crate) fn reference_name(s: &str) -> Option<&str> {
    let phrase = s
        .strip_prefix('`')
        .and_then(|s| s.strip_suffix("`_"))
        .filter(|s| !s.is_empty() && !s.starts_with(' ') && !ends_escaping(s));
    phrase.or_else(|| {
        s.strip_suffix('_')
            .filter(|s| !s.is_empty() && simple_name(s) == s.len())
    })
}

/// Whether `content` can stand between the backquotes of a role that takes its
/// content verbatim. There is no escape for a backquote in such a role.
pub(crate) fn fits_raw_role(content: &str) -> bool {
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1 + char_at(content, i + 1).map_or(1, char::len_utf8),
            b'`' => {
                let next = char_at(content, i + 1);
                if can_end_before(next) || next == Some('_') || next == Some(':') {
                    return false;
                }
                i += 1;
            }
            b'\n' => return false,
            _ => i += 1,
        }
    }
    i == bytes.len()
        && !content.is_empty()
        && !content.starts_with(char::is_whitespace)
        && !content.ends_with(char::is_whitespace)
}

// ── Roles ───────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoleBase {
    Code,
    Math,
    Raw,
    Other,
}

#[derive(Clone, Debug)]
pub(crate) struct RoleDef {
    pub base: RoleBase,
    /// The `:language:` or `:format:` option.
    pub detail: String,
}

/// The interpreted text roles declared so far.
#[derive(Clone, Default)]
pub(crate) struct Roles {
    declared: HashMap<String, RoleDef>,
    default: String,
}

impl Roles {
    /// Take note of a `role` or `default-role` directive.
    pub fn declare(&mut self, head: &DirectiveHead<'_>) {
        if head.name.eq_ignore_ascii_case("default-role") {
            self.default = head.argument.trim().to_ascii_lowercase();
        }
        if !head.name.eq_ignore_ascii_case("role") {
            return;
        }
        let argument = head.argument.trim().to_lowercase();
        let (name, base) = match argument.split_once('(') {
            Some((name, base)) => (name.trim(), base.trim_end_matches(')').trim()),
            None => (argument.as_str(), ""),
        };
        let mut role = self.get(base).unwrap_or(RoleDef {
            base: if base == "raw" {
                RoleBase::Raw
            } else {
                RoleBase::Other
            },
            detail: String::new(),
        });
        if let Some(detail) = head.option("language").or_else(|| head.option("format")) {
            role.detail = detail.trim().to_string();
        }
        self.declared.insert(name.to_string(), role);
    }

    /// What `role` is based on, if that is known. The default role is empty.
    pub fn get(&self, role: &str) -> Option<RoleDef> {
        let name = if role.is_empty() {
            self.default.clone()
        } else {
            role.to_lowercase()
        };
        if let Some(role) = self.declared.get(&name) {
            return Some(role.clone());
        }
        let base = match name.as_str() {
            "code" => RoleBase::Code,
            "math" => RoleBase::Math,
            _ => return None,
        };
        Some(RoleDef {
            base,
            detail: String::new(),
        })
    }

    /// Whether `role` takes its content with backslashes and all.
    pub fn is_verbatim(&self, role: &str) -> bool {
        self.get(role).is_some_and(|r| r.base != RoleBase::Other)
    }
}

// ── Source text ─────────────────────────────────────────────────────────────

/// The text of a construct's lines joined by `\n`, with positions that map back
/// to the source.
pub(crate) struct Joined<'s> {
    src: &'s str,
    base: usize,
    text: Cow<'s, str>,
    /// (offset in `text`, absolute source offset) of each line.
    lines: Vec<(usize, usize)>,
}

impl<'s> Joined<'s> {
    /// `lines` holds absolute `(start, end)` ranges; `src` starts at `base`.
    pub fn new(src: &'s str, base: usize, lines: &[(usize, usize)]) -> Self {
        let get = |&(a, b): &(usize, usize)| &src[a - base..b - base];
        if let [line] = lines {
            return Joined {
                src,
                base,
                text: Cow::Borrowed(get(line)),
                lines: vec![(0, line.0)],
            };
        }
        let mut text = String::new();
        let mut map = Vec::with_capacity(lines.len().max(1));
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            map.push((text.len(), line.0));
            text.push_str(get(line));
        }
        if map.is_empty() {
            map.push((0, base));
        }
        Joined {
            src,
            base,
            text: Cow::Owned(text),
            lines: map,
        }
    }

    pub fn abs(&self, pos: usize) -> usize {
        let (at, src) = self.lines[self.lines.partition_point(|&(at, _)| at <= pos).max(1) - 1];
        src + (pos - at)
    }

    fn span(&self, start: usize, end: usize) -> Span {
        let start = self.abs(start);
        Span::new(start, self.abs(end).max(start))
    }

    /// A slice that contains no line ending, borrowed from the source.
    fn line_slice(&self, start: usize, end: usize) -> &'s str {
        let from = self.abs(start) - self.base;
        &self.src[from..from + (end - start)]
    }

    /// A slice with line endings turned into spaces.
    fn flat(&self, start: usize, end: usize) -> Cow<'s, str> {
        if self.text[start..end].contains('\n') {
            Cow::Owned(self.text[start..end].replace('\n', " "))
        } else {
            Cow::Borrowed(self.line_slice(start, end))
        }
    }
}

// ── Parser ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum Delimiter {
    Star,
    DoubleStar,
    Literal,
    Backquote,
    Bar,
}

enum Suffix {
    None,
    Reference(RefKind),
    /// A `:role:` after the closing backquote; range of the role name.
    Role(usize, usize),
}

struct Inlines<'j, 's, S> {
    joined: &'j Joined<'s>,
    text: &'j str,
    roles: &'j Roles,
    sink: &'j mut S,
    /// Start of the pending text run, and of its part not yet in `owned`.
    run: usize,
    copied: usize,
    /// The pending run's text once an escape has made it differ from the source.
    owned: Option<String>,
    unclosed: [bool; 5],
    /// Name-like runs up to these offsets are known not to be references,
    /// email addresses or role names.
    not_reference: usize,
    not_email: usize,
    not_role: usize,
    /// The open element when parsing a definition term, which ` : ` divides.
    term: Option<(TagEnd, usize)>,
}

/// Parse inline markup.
pub(crate) fn parse<'s, S: Sink<'s>>(joined: &Joined<'s>, roles: &Roles, sink: &mut S) {
    Inlines::new(joined, roles, sink).run();
}

/// Parse a string of inline markup on its own.
#[cfg(feature = "rescribe")]
pub(crate) fn parse_text<'s, S: Sink<'s>>(text: &'s str, roles: &Roles, sink: &mut S) {
    let joined = Joined::new(text, 0, &[(0, text.len())]);
    parse(&joined, roles, sink);
}

/// Parse a definition list term with its classifiers, including their
/// start and end events.
pub(crate) fn parse_term<'s, S: Sink<'s>>(joined: &Joined<'s>, roles: &Roles, sink: &mut S) {
    sink.start_definition_term(joined.abs(0));
    let mut p = Inlines::new(joined, roles, sink);
    p.term = Some((TagEnd::DefinitionTerm, 0));
    p.run();
}

impl<'j, 's, S: Sink<'s>> Inlines<'j, 's, S> {
    fn new(joined: &'j Joined<'s>, roles: &'j Roles, sink: &'j mut S) -> Self {
        Inlines {
            joined,
            text: &joined.text,
            roles,
            sink,
            run: 0,
            copied: 0,
            owned: None,
            unclosed: [false; 5],
            not_reference: 0,
            not_email: 0,
            not_role: 0,
            term: None,
        }
    }

    fn byte(&self, pos: usize) -> u8 {
        self.text.as_bytes().get(pos).copied().unwrap_or(0)
    }

    fn end(&mut self, tag: TagEnd, start: usize, end: usize) {
        let span = self.joined.span(start, end);
        self.sink.end(tag, span);
    }

    fn begin_run(&mut self, pos: usize) {
        self.run = pos;
        self.copied = pos;
    }

    fn flush(&mut self, end: usize) {
        let content = match self.owned.take() {
            Some(mut s) => {
                // An escape may reach past the end of an embedded link's label.
                s.push_str(self.text.get(self.copied..end).unwrap_or_default());
                Cow::Owned(s)
            }
            None => Cow::Borrowed(self.joined.line_slice(self.run, end)),
        };
        if !content.is_empty() {
            self.sink.text(content, self.joined.span(self.run, end));
        }
        self.begin_run(end);
    }

    /// Leave `text[from..to]` out of the pending run.
    fn omit(&mut self, from: usize, to: usize) {
        let part = &self.text[self.copied..from];
        self.owned.get_or_insert_default().push_str(part);
        self.copied = to;
    }

    /// Handle the backslash at `pos`; returns the position after the escape.
    fn escape(&mut self, pos: usize) -> usize {
        match char_at(self.text, pos + 1) {
            Some(c) if c.is_whitespace() => {
                let end = pos + 1 + c.len_utf8();
                self.omit(pos, end);
                end
            }
            Some(c) => {
                self.omit(pos, pos + 1);
                pos + 1 + c.len_utf8()
            }
            None => {
                self.omit(pos, pos + 1);
                pos + 1
            }
        }
    }

    fn soft_break(&mut self, pos: usize) {
        self.flush(pos);
        self.sink.soft_break(self.joined.span(pos, pos + 1));
        self.begin_run(pos + 1);
    }

    fn run(mut self) {
        let mut i = 0;
        while i < self.text.len() {
            i = match self.byte(i) {
                b'\\' => self.escape(i),
                b'\n' => {
                    self.soft_break(i);
                    i + 1
                }
                b'*' | b'`' | b'|' | b'[' | b'_' => self.markup(i),
                b':' if self.divides_term(i) => {
                    self.next_classifier(i);
                    let rest = &self.text[i + 1..];
                    let next = i + 1 + (rest.len() - rest.trim_start_matches(' ').len());
                    self.begin_run(next);
                    self.term = Some((TagEnd::Classifier, next));
                    next
                }
                b':' => self.markup(i),
                c if c.is_ascii() && !c.is_ascii_alphanumeric() => i + 1,
                _ => self.word(i),
            };
        }
        let end = self.text.len();
        self.flush(end);
        if let Some((tag, start)) = self.term {
            self.end(tag, start, end);
        }
    }

    fn divides_term(&self, pos: usize) -> bool {
        self.term.is_some() && pos > 0 && self.byte(pos - 1) == b' ' && self.byte(pos + 1) == b' '
    }

    fn next_classifier(&mut self, colon: usize) {
        let end = self.text[..colon].trim_end_matches(' ').len();
        if end > self.run {
            self.flush(end.max(self.copied));
        } else {
            self.owned = None;
        }
        if let Some((tag, start)) = self.term {
            self.end(tag, start, end.max(start));
        }
        self.sink.start_classifier(self.joined.abs(colon));
    }

    /// Text without markup, but with escapes and line breaks.
    fn plain(&mut self, start: usize, end: usize) {
        self.begin_run(start);
        let mut i = start;
        while i < end {
            i = match self.byte(i) {
                b'\\' => self.escape(i).min(end),
                b'\n' => {
                    self.soft_break(i);
                    i + 1
                }
                _ => i + 1,
            };
        }
        self.flush(end);
    }

    /// The content and end of an element that has just been started.
    fn content(&mut self, tag: TagEnd, outer: (usize, usize), inner: (usize, usize)) {
        self.plain(inner.0, inner.1);
        self.end(tag, outer.0, outer.1);
    }

    // ── Words: references, URLs and email addresses ─────────────────────────

    fn word(&mut self, i: usize) -> usize {
        let Some(c) = char_at(self.text, i) else {
            return i + 1;
        };
        let next = i + c.len_utf8();
        let prev = char_before(self.text, i);
        if !c.is_alphanumeric() || prev.is_some_and(char::is_alphanumeric) || !can_start_after(prev)
        {
            return next;
        }
        let standalone = self
            .url_at(i)
            .map(|end| (Cow::Borrowed(self.joined.line_slice(i, end)), end))
            .or_else(|| {
                let end = self.email_at(i)?;
                let url = format!("mailto:{}", &self.text[i..end]);
                Some((Cow::Owned(url), end))
            });
        if let Some((url, end)) = standalone {
            self.flush(i);
            let at = self.joined.abs(i);
            self.sink.start_link(url, LinkKind::Standalone, at);
            self.content(TagEnd::Link, (i, end), (i, end));
            return end;
        }
        if i < self.not_reference {
            return next;
        }
        let name_end = i + simple_name(&self.text[i..]);
        let kind = match (self.byte(name_end), self.byte(name_end + 1)) {
            (b'_', b'_') if self.ends_at(name_end + 2) => RefKind::Anonymous,
            (b'_', _) if self.ends_at(name_end + 1) => RefKind::Named,
            _ => {
                self.not_reference = name_end;
                return next;
            }
        };
        let end = name_end + if kind == RefKind::Named { 1 } else { 2 };
        self.flush(i);
        let name = Cow::Borrowed(self.joined.line_slice(i, name_end));
        self.sink.start_reference(name, kind, self.joined.abs(i));
        self.content(TagEnd::Reference, (i, end), (i, name_end));
        self.begin_run(end);
        end
    }

    fn ends_at(&self, pos: usize) -> bool {
        pos <= self.text.len() && can_end_before(char_at(self.text, pos))
    }

    fn url_at(&self, i: usize) -> Option<usize> {
        let rest = &self.text[i..];
        // The longest known scheme has 11 characters.
        let colon = rest.bytes().take(12).position(|b| b == b':')?;
        if !is_scheme(&rest[..colon]) {
            return None;
        }
        let body = &rest[colon + 1..];
        let len = body
            .bytes()
            .take_while(|&b| b.is_ascii_alphanumeric() || b"-_.!~*'()[];/:@&=+$,%#?".contains(&b))
            .count();
        let body = body[..len]
            .trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && !"_~*/=+#&".contains(c));
        let end = i + colon + 1 + body.len();
        (!body.is_empty() && self.ends_at(end)).then_some(end)
    }

    fn email_at(&mut self, i: usize) -> Option<usize> {
        if i < self.not_email {
            return None;
        }
        let rest = &self.text[i..];
        let run = |s: &str| {
            let len = s
                .bytes()
                .take_while(|&b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
                .count();
            len
        };
        let local = run(rest);
        if self.byte(i + local) == b'@' && !rest[..local].ends_with('.') {
            let host_start = i + local + 1;
            let host = &self.text[host_start..host_start + run(&self.text[host_start..])];
            let host = host.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            let end = host_start + host.len();
            if host.starts_with(|c: char| c.is_ascii_alphanumeric()) && self.ends_at(end) {
                return Some(end);
            }
        }
        self.not_email = i + local;
        None
    }

    // ── Delimited markup ────────────────────────────────────────────────────

    /// Try the start-string at `i`; returns the position after the element, or
    /// after the start-string when it is only text.
    fn markup(&mut self, i: usize) -> usize {
        let prev = char_before(self.text, i);
        let (delimiter, open) = match (self.byte(i), self.byte(i + 1)) {
            (b'*', b'*') => (Delimiter::DoubleStar, i + 2),
            (b'*', _) => (Delimiter::Star, i + 1),
            (b'|', _) => (Delimiter::Bar, i + 1),
            (b'`', b'`') => (Delimiter::Literal, i + 2),
            (b'`', _) => (Delimiter::Backquote, i + 1),
            (b'_', b'`') => (Delimiter::Backquote, i + 2),
            (b'[', _) => {
                return match self.note_reference(i, prev) {
                    Some(end) => end,
                    None => i + 1,
                };
            }
            (b':', _) if can_start_after(prev) && i + 1 >= self.not_role => {
                let end = i + 1 + simple_name(&self.text[i + 1..]);
                if end > i + 1 && self.byte(end) == b':' && self.byte(end + 1) == b'`' {
                    let role = (i + 1, end);
                    return match self.interpreted(i, Some(role), end + 2) {
                        Some(end) => end,
                        None => end + 2,
                    };
                }
                self.not_role = end;
                return i + 1;
            }
            _ => return i + 1,
        };
        if !can_start_after(prev) || !self.opens(prev, open) {
            return open;
        }
        let end = match (self.byte(i), delimiter) {
            (b'`', Delimiter::Backquote) => self.interpreted(i, None, open),
            (_, Delimiter::Literal) => self.find_close(delimiter, open, false).map(|(close, _)| {
                self.flush(i);
                let content = self.joined.flat(open, close);
                self.sink.code(content, self.joined.span(i, close + 2));
                close + 2
            }),
            (b'_', _) => self.find_close(delimiter, open, true).map(|(close, _)| {
                self.flush(i);
                let name = unescape(self.joined.flat(open, close));
                self.sink
                    .inline_target(name, self.joined.span(i, close + 1));
                close + 1
            }),
            (_, Delimiter::Bar) => self
                .find_close(delimiter, open, true)
                .map(|(close, suffix)| {
                    self.flush(i);
                    let name = unescape(self.joined.flat(open, close));
                    let (reference, end) = match suffix {
                        Suffix::Reference(RefKind::Anonymous) => {
                            (Some(RefKind::Anonymous), close + 3)
                        }
                        Suffix::Reference(kind) => (Some(kind), close + 2),
                        _ => (None, close + 1),
                    };
                    let span = self.joined.span(i, end);
                    self.sink.substitution_ref(name, reference, span);
                    end
                }),
            (_, Delimiter::DoubleStar) => {
                self.find_close(delimiter, open, true).map(|(close, _)| {
                    self.flush(i);
                    self.sink.start_strong(self.joined.abs(i));
                    self.content(TagEnd::Strong, (i, close + 2), (open, close));
                    close + 2
                })
            }
            _ => self.find_close(delimiter, open, true).map(|(close, _)| {
                self.flush(i);
                self.sink.start_emphasis(self.joined.abs(i));
                self.content(TagEnd::Emphasis, (i, close + 1), (open, close));
                close + 1
            }),
        };
        match end {
            Some(end) => {
                self.begin_run(end);
                end
            }
            None => {
                let span = self.joined.span(i, open);
                self.sink.diagnostic(
                    Diagnostic::new(
                        Severity::Warning,
                        "inline markup start-string without end-string",
                    )
                    .with_span(span)
                    .with_code("rst::unclosed-inline"),
                );
                open
            }
        }
    }

    /// Whether the text at `open` can follow a start-string.
    fn opens(&self, prev: Option<char>, open: usize) -> bool {
        char_at(self.text, open)
            .is_some_and(|c| !c.is_whitespace() && Some(c) != matching_quote(prev))
    }

    fn note_reference(&mut self, i: usize, prev: Option<char>) -> Option<usize> {
        if !can_start_after(prev) {
            return None;
        }
        let start = i + 1;
        let label_end = match self.byte(start) {
            b'*' => start + 1,
            b'#' => start + 1 + simple_name(&self.text[start + 1..]),
            _ => start + simple_name(&self.text[start..]),
        };
        let end = label_end + 2;
        if label_end == start || !self.text[label_end..].starts_with("]_") || !self.ends_at(end) {
            return None;
        }
        self.flush(i);
        let label = self.joined.line_slice(start, label_end);
        let span = self.joined.span(i, end);
        if is_footnote_label(label) {
            self.sink.footnote_ref(label.into(), span);
        } else {
            self.sink.citation_ref(label.into(), span);
        }
        self.begin_run(end);
        Some(end)
    }

    fn suffix_at(&self, pos: usize) -> Option<Suffix> {
        match (self.byte(pos), self.byte(pos + 1)) {
            (b'_', b'_') if self.ends_at(pos + 2) => {
                return Some(Suffix::Reference(RefKind::Anonymous));
            }
            (b'_', _) if self.ends_at(pos + 1) => return Some(Suffix::Reference(RefKind::Named)),
            (b':', _) => {
                let end = pos + 1 + simple_name(&self.text[pos + 1..]);
                if end > pos + 1 && self.byte(end) == b':' && self.ends_at(end + 1) {
                    return Some(Suffix::Role(pos + 1, end));
                }
            }
            _ => {}
        }
        self.ends_at(pos).then_some(Suffix::None)
    }

    /// Find the end-string for content starting at `open`.
    fn find_close(
        &mut self,
        delimiter: Delimiter,
        open: usize,
        escapes: bool,
    ) -> Option<(usize, Suffix)> {
        if self.unclosed[delimiter as usize] {
            return None;
        }
        let close = match delimiter {
            Delimiter::Star => "*",
            Delimiter::DoubleStar => "**",
            Delimiter::Literal => "``",
            Delimiter::Backquote => "`",
            Delimiter::Bar => "|",
        };
        let mut i = open;
        while i < self.text.len() {
            let b = self.byte(i);
            if escapes && b == b'\\' {
                i += 1 + char_at(self.text, i + 1).map_or(0, char::len_utf8);
                continue;
            }
            if b == close.as_bytes()[0]
                && i > open
                && self.text[i..].starts_with(close)
                && char_before(self.text, i).is_some_and(|c| !c.is_whitespace())
            {
                let after = i + close.len();
                let suffix = match delimiter {
                    Delimiter::Backquote | Delimiter::Bar => self.suffix_at(after),
                    _ => self.ends_at(after).then_some(Suffix::None),
                };
                if let Some(suffix) = suffix {
                    return Some((i, suffix));
                }
            }
            i += 1;
        }
        self.unclosed[delimiter as usize] = true;
        None
    }

    /// Interpreted text or a phrase reference, with content starting at `open`.
    fn interpreted(
        &mut self,
        start: usize,
        prefix: Option<(usize, usize)>,
        open: usize,
    ) -> Option<usize> {
        if !self.opens(None, open) {
            return None;
        }
        let (close, suffix) = self.find_close(Delimiter::Backquote, open, true)?;
        self.flush(start);
        let inner = (open, close);
        let end = match (prefix, suffix) {
            (None, Suffix::Reference(kind)) => {
                let end = close + if kind == RefKind::Anonymous { 3 } else { 2 };
                self.phrase_reference((start, end), inner, kind);
                end
            }
            (Some((a, b)), _) => {
                self.role((a, b), (start, close + 1), inner);
                close + 1
            }
            (None, Suffix::Role(a, b)) => {
                self.role((a, b), (start, b + 1), inner);
                b + 1
            }
            (None, Suffix::None) => {
                self.role((0, 0), (start, close + 1), inner);
                close + 1
            }
        };
        self.begin_run(end);
        Some(end)
    }

    fn role(&mut self, role: (usize, usize), outer: (usize, usize), inner: (usize, usize)) {
        let role = Cow::Borrowed(if role.0 == role.1 {
            ""
        } else {
            self.joined.line_slice(role.0, role.1)
        });
        if self.roles.is_verbatim(&role) {
            let content = self.joined.flat(inner.0, inner.1);
            let span = self.joined.span(outer.0, outer.1);
            self.sink.raw_role(role, content, span);
        } else {
            self.sink.start_role(role, self.joined.abs(outer.0));
            self.content(TagEnd::Role, outer, inner);
        }
    }

    fn phrase_reference(&mut self, outer: (usize, usize), inner: (usize, usize), kind: RefKind) {
        let content = &self.text[inner.0..inner.1];
        let embedded = content
            .strip_suffix('>')
            .and_then(|c| c.rfind('<'))
            .filter(|&lt| lt == 0 || content[..lt].ends_with(|c: char| c.is_whitespace()))
            .map(|lt| inner.0 + lt)
            .filter(|&lt| lt + 1 < inner.1 - 1);
        let Some(lt) = embedded else {
            let name = unescape(self.joined.flat(inner.0, inner.1));
            self.sink
                .start_reference(name, kind, self.joined.abs(outer.0));
            return self.content(TagEnd::Reference, outer, inner);
        };
        let raw = self.joined.flat(lt + 1, inner.1 - 1);
        let label_end = inner.0 + self.text[inner.0..lt].trim_end().len();
        let label = if label_end > inner.0 {
            (inner.0, label_end)
        } else {
            (lt + 1, inner.1 - 1)
        };
        let is_anonymous = kind == RefKind::Anonymous;
        let at = self.joined.abs(outer.0);
        let tag = if ends_as_reference(&raw) && !is_uri(&raw) {
            let name = match raw {
                Cow::Borrowed(s) => unescape(Cow::Borrowed(&s[..s.len() - 1])),
                Cow::Owned(mut s) => {
                    s.pop();
                    Cow::Owned(unescape(Cow::Owned(s)).into_owned())
                }
            };
            let kind = if is_anonymous {
                RefKind::AnonymousAlias
            } else {
                RefKind::Alias
            };
            self.sink.start_reference(name, kind, at);
            TagEnd::Reference
        } else {
            let kind = if is_anonymous {
                LinkKind::EmbeddedAnonymous
            } else {
                LinkKind::Embedded
            };
            self.sink.start_link(unescape_url(raw), kind, at);
            TagEnd::Link
        };
        self.content(tag, outer, label);
    }
}

/// `1`, `#`, `#name` and `*` label footnotes; other names label citations.
pub(crate) fn is_footnote_label(label: &str) -> bool {
    label == "*" || label.starts_with('#') || label.bytes().all(|b| b.is_ascii_digit())
}
